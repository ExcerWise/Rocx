#![forbid(unsafe_code)]

//! Pure-Rust POSIX `ustar` `.tar.gz` and Debian `.deb` (`ar`) package builder.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;

use flate2::Compression;
use flate2::write::GzEncoder;

/// Entry stored inside a POSIX `ustar` tar archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TarEntryKind {
    Regular { mode: u32, data: Vec<u8> },
    Symlink { target: String },
    Directory { mode: u32 },
}

/// One member inside a tar archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TarEntry {
    /// Archive path (e.g. `"./usr/bin/rocx"`).
    pub path: String,
    /// Entry kind and payload.
    pub kind: TarEntryKind,
}

/// Builds a deterministic gzipped POSIX `ustar` tar archive from `entries`.
pub fn build_tar_gz(entries: &[TarEntry]) -> Result<Vec<u8>, String> {
    let mut tar_buf = Vec::new();
    for entry in entries {
        write_ustar_entry(&mut tar_buf, entry)?;
    }
    tar_buf.resize(tar_buf.len() + 1024, 0);

    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(&tar_buf)
        .map_err(|e| format!("gzip write failed: {e}"))?;
    encoder
        .finish()
        .map_err(|e| format!("gzip finish failed: {e}"))
}

fn write_ustar_entry(out: &mut Vec<u8>, entry: &TarEntry) -> Result<(), String> {
    let (name, prefix) = split_ustar_path(&entry.path)?;
    let (typeflag, mode, size, linkname, payload) = match &entry.kind {
        TarEntryKind::Regular { mode, data } => {
            (b'0', *mode, data.len(), "", Some(data.as_slice()))
        }
        TarEntryKind::Symlink { target } => (b'2', 0o777, 0, target.as_str(), None),
        TarEntryKind::Directory { mode } => (b'5', *mode, 0, "", None),
    };
    if linkname.len() > 100 {
        return Err(format!("tar symlink target `{linkname}` exceeds 100 bytes"));
    }

    let mut hdr = [0u8; 512];
    copy_ascii_field(&mut hdr[0..100], name);
    write_octal_field(&mut hdr[100..108], mode as u64, 7);
    write_octal_field(&mut hdr[108..116], 0, 7);
    write_octal_field(&mut hdr[116..124], 0, 7);
    write_octal_field(&mut hdr[124..136], size as u64, 11);
    write_octal_field(&mut hdr[136..148], 0, 11);
    hdr[148..156].fill(b' ');
    hdr[156] = typeflag;
    copy_ascii_field(&mut hdr[157..257], linkname);
    hdr[257..263].copy_from_slice(b"ustar\0");
    hdr[263..265].copy_from_slice(b"00");
    copy_ascii_field(&mut hdr[265..297], "root");
    copy_ascii_field(&mut hdr[297..329], "root");
    write_octal_field(&mut hdr[329..337], 0, 7);
    write_octal_field(&mut hdr[337..345], 0, 7);
    copy_ascii_field(&mut hdr[345..500], prefix);

    let checksum: u32 = hdr.iter().map(|&b| u32::from(b)).sum();
    let chk_str = format!("{checksum:06o}\0 ");
    hdr[148..156].copy_from_slice(chk_str.as_bytes());

    out.extend_from_slice(&hdr);
    if let Some(data) = payload {
        out.extend_from_slice(data);
        let rem = data.len() % 512;
        if rem != 0 {
            out.resize(out.len() + (512 - rem), 0);
        }
    }
    Ok(())
}

fn split_ustar_path(path: &str) -> Result<(&str, &str), String> {
    if path.len() <= 100 {
        return Ok((path, ""));
    }
    for (idx, ch) in path.char_indices() {
        if ch == '/' && idx > 0 && idx <= 155 {
            let name = &path[idx + 1..];
            if !name.is_empty() && name.len() <= 100 {
                return Ok((name, &path[..idx]));
            }
        }
    }
    Err(format!("tar path `{path}` exceeds ustar limits"))
}

fn copy_ascii_field(dst: &mut [u8], src: &str) {
    let len = src.len().min(dst.len());
    dst[..len].copy_from_slice(&src.as_bytes()[..len]);
}

fn write_octal_field(dst: &mut [u8], val: u64, digits: usize) {
    let formatted = format!("{val:0digits$o}");
    let bytes = formatted.as_bytes();
    let copy_len = bytes.len().min(digits);
    dst[..copy_len].copy_from_slice(&bytes[..copy_len]);
    if copy_len < dst.len() {
        dst[copy_len] = 0;
    }
}

/// Writes a GNU `ar` archive (`!<arch>\n`) from `(member_name, payload)` pairs.
pub fn build_ar_archive(members: &[(&str, &[u8])]) -> Result<Vec<u8>, String> {
    let mut out = Vec::from(&b"!<arch>\n"[..]);
    for (name, data) in members {
        if name.len() > 16 {
            return Err(format!("ar member name `{name}` exceeds 16 bytes"));
        }
        let header = format!(
            "{name:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            0,
            0,
            0,
            100644,
            data.len()
        );
        if header.len() != 60 {
            return Err("invalid ar header length".to_owned());
        }
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(data);
        if !data.len().is_multiple_of(2) {
            out.push(b'\n');
        }
    }
    Ok(out)
}

/// Metadata required to assemble a Debian `.deb` package for Rocx.
#[derive(Debug, Clone)]
pub struct DebPackageSpec {
    pub package_name: String,
    pub version: String,
    pub deb_arch: String,
    pub maintainer: String,
    pub homepage: String,
    pub description: String,
    pub data_entries: Vec<TarEntry>,
}

/// Builds a Debian `.deb` binary package file at `out_path`.
pub fn write_deb_package(spec: &DebPackageSpec, out_path: &Path) -> Result<(), String> {
    let installed_bytes: usize = spec
        .data_entries
        .iter()
        .map(|e| match &e.kind {
            TarEntryKind::Regular { data, .. } => data.len(),
            _ => 0,
        })
        .sum();
    let installed_kb = (installed_bytes / 1024).max(1);

    let control = format!(
        "Package: {}\n\
         Version: {}\n\
         Section: editors\n\
         Priority: optional\n\
         Architecture: {}\n\
         Installed-Size: {installed_kb}\n\
         Maintainer: {}\n\
         Homepage: {}\n\
         Depends: libc6, libfontconfig1, libx11-6 | libwayland-client0\n\
         Description: {}\n\
         \x20 Native Rust document editor with lossless OOXML (.docx/.dotx) fidelity,\n\
         \x20 headless CLI, and sandboxed document loading.\n",
        spec.package_name,
        spec.version,
        spec.deb_arch,
        spec.maintainer,
        spec.homepage,
        spec.description,
    );

    let postinst = b"#!/bin/sh\nset -e\nif command -v update-mime-database >/dev/null 2>&1; then\n  update-mime-database /usr/share/mime >/dev/null 2>&1 || true\nfi\nif command -v update-desktop-database >/dev/null 2>&1; then\n  update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true\nfi\nif command -v gtk-update-icon-cache >/dev/null 2>&1; then\n  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor >/dev/null 2>&1 || true\nfi\nexit 0\n";
    let postrm = b"#!/bin/sh\nset -e\nif command -v update-mime-database >/dev/null 2>&1; then\n  update-mime-database /usr/share/mime >/dev/null 2>&1 || true\nfi\nif command -v update-desktop-database >/dev/null 2>&1; then\n  update-desktop-database -q /usr/share/applications >/dev/null 2>&1 || true\nfi\nif command -v gtk-update-icon-cache >/dev/null 2>&1; then\n  gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor >/dev/null 2>&1 || true\nfi\nexit 0\n";

    let control_entries = [
        TarEntry {
            path: "./control".to_owned(),
            kind: TarEntryKind::Regular {
                mode: 0o644,
                data: control.into_bytes(),
            },
        },
        TarEntry {
            path: "./postinst".to_owned(),
            kind: TarEntryKind::Regular {
                mode: 0o755,
                data: postinst.to_vec(),
            },
        },
        TarEntry {
            path: "./postrm".to_owned(),
            kind: TarEntryKind::Regular {
                mode: 0o755,
                data: postrm.to_vec(),
            },
        },
    ];

    let data_entries_with_dirs = with_parent_directories(&spec.data_entries);
    let control_tar_gz = build_tar_gz(&control_entries)?;
    let data_tar_gz = build_tar_gz(&data_entries_with_dirs)?;
    let deb_bytes = build_ar_archive(&[
        ("debian-binary", b"2.0\n"),
        ("control.tar.gz", &control_tar_gz),
        ("data.tar.gz", &data_tar_gz),
    ])?;

    if let Some(parent) = out_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(out_path, deb_bytes).map_err(|e| e.to_string())
}

/// Inserts missing `./dir/` entries in sorted order so dpkg extracts cleanly.
#[must_use]
pub fn with_parent_directories(entries: &[TarEntry]) -> Vec<TarEntry> {
    let mut dirs = BTreeSet::new();
    for entry in entries {
        let mut cur = entry.path.as_str();
        while let Some((parent, _)) = cur.rsplit_once('/') {
            if parent.is_empty() || parent == "." {
                break;
            }
            dirs.insert(format!("{parent}/"));
            cur = parent;
        }
    }
    let mut out = Vec::with_capacity(dirs.len() + entries.len());
    for dir in dirs {
        out.push(TarEntry {
            path: dir,
            kind: TarEntryKind::Directory { mode: 0o755 },
        });
    }
    out.extend(entries.iter().cloned());
    out
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;
    use std::time::{SystemTime, UNIX_EPOCH};

    use flate2::read::GzDecoder;

    use super::{DebPackageSpec, TarEntry, TarEntryKind, write_deb_package};

    #[test]
    fn builds_valid_ar_and_ustar_deb_package() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let out = std::env::temp_dir().join(format!("rocx-deb-test-{nanos}.deb"));
        let spec = DebPackageSpec {
            package_name: "rocx".to_owned(),
            version: "0.1.0".to_owned(),
            deb_arch: "amd64".to_owned(),
            maintainer: "Hefaistos68 <dev@hefaistos68.dev>".to_owned(),
            homepage: "https://rocx.dev".to_owned(),
            description: "Rocx document editor".to_owned(),
            data_entries: vec![
                TarEntry {
                    path: "./usr/lib/rocx/rocx".to_owned(),
                    kind: TarEntryKind::Regular {
                        mode: 0o755,
                        data: b"elf-bin".to_vec(),
                    },
                },
                TarEntry {
                    path: "./usr/bin/rocx".to_owned(),
                    kind: TarEntryKind::Symlink {
                        target: "../lib/rocx/rocx".to_owned(),
                    },
                },
            ],
        };
        write_deb_package(&spec, &out).expect("write .deb");
        let bytes = std::fs::read(&out).unwrap();
        assert!(bytes.starts_with(b"!<arch>\n"));

        // Walk `ar` members and verify order + decompressed control/data tar headers.
        let mut cursor = 8usize;
        let mut names = Vec::new();
        while cursor + 60 <= bytes.len() {
            let hdr = std::str::from_utf8(&bytes[cursor..cursor + 60]).unwrap();
            let name = hdr[..16].trim().to_owned();
            let size: usize = hdr[48..58].trim().parse().unwrap();
            let payload = &bytes[cursor + 60..cursor + 60 + size];
            names.push(name.clone());

            if name == "debian-binary" {
                assert_eq!(payload, b"2.0\n");
            } else if name == "control.tar.gz" {
                let mut dec = GzDecoder::new(payload);
                let mut tar = Vec::new();
                dec.read_to_end(&mut tar).unwrap();
                let txt = String::from_utf8_lossy(&tar);
                assert!(txt.contains("./control"));
                assert!(txt.contains("Package: rocx"));
                assert!(txt.contains("./postinst"));
            } else if name == "data.tar.gz" {
                let mut dec = GzDecoder::new(payload);
                let mut tar = Vec::new();
                dec.read_to_end(&mut tar).unwrap();
                // Verify ustar checksum on first header.
                let first_hdr = &tar[0..512];
                let expected_sum: u32 = first_hdr[..148]
                    .iter()
                    .chain(std::iter::repeat_n(&b' ', 8))
                    .chain(first_hdr[156..512].iter())
                    .map(|&b| u32::from(b))
                    .sum();
                let stored_oct = std::str::from_utf8(&first_hdr[148..154]).unwrap();
                assert_eq!(u32::from_str_radix(stored_oct, 8).unwrap(), expected_sum);
                assert!(String::from_utf8_lossy(&tar).contains("elf-bin"));
            }
            cursor += 60 + size + (size % 2);
        }
        assert_eq!(
            names,
            vec!["debian-binary", "control.tar.gz", "data.tar.gz"]
        );

        let _ = std::fs::remove_file(&out);
    }
}
