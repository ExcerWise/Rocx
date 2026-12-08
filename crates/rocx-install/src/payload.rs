#![forbid(unsafe_code)]

//! Verified zip payload packing, self-contained executable trailer embedding, and safe extraction.

use std::fs::{self, File, OpenOptions};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::error::InstallError;
use crate::manifest::InstalledFileRecord;

/// 12-byte magic trailer identifying an embedded payload appended to `rocx-installer`.
pub const PAYLOAD_TRAILER_MAGIC: &[u8; 12] = b"ROCXPAYLOAD1";
/// Footer length: `12-byte magic + 8-byte u64 payload size + 32-byte SHA-256 = 52 bytes`.
pub const PAYLOAD_FOOTER_LEN: usize = 52;
/// Maximum permitted compressed payload size (`512 MiB`).
pub const MAX_PAYLOAD_ZIP_BYTES: u64 = 512 * 1024 * 1024;
/// Maximum extracted files allowed in one payload archive.
pub const MAX_PAYLOAD_FILES: usize = 512;
/// Maximum uncompressed size of any single extracted file (`256 MiB`).
pub const MAX_SINGLE_FILE_BYTES: u64 = 256 * 1024 * 1024;

/// Where the installer reads application artifacts from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayloadSource {
    /// Embedded zip trailer inside the currently running installer executable.
    EmbeddedSelf,
    /// Explicit `.zip` payload archive on disk.
    ZipFile(PathBuf),
    /// Unpacked directory containing staged files.
    Directory(PathBuf),
}

/// Entry packed into a Rocx distribution payload archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadPackEntry {
    /// Forward-slash relative destination path (for example `"rocx.exe"` or `"Contents/MacOS/rocx"`).
    pub relative_path: String,
    /// Source file path on disk.
    pub source_path: PathBuf,
    /// Whether POSIX `0o755` permissions should be recorded.
    pub executable: bool,
}

/// Validates and normalizes a forward-slash relative path, rejecting traversal or absolute segments.
pub fn validate_relative_payload_path(raw: &str) -> Result<PathBuf, InstallError> {
    if raw.is_empty() || raw.contains('\0') || raw.contains('\\') {
        return Err(InstallError::InvalidPayload(format!(
            "invalid payload entry path `{raw}`"
        )));
    }
    let rel = Path::new(raw);
    if rel.is_absolute() {
        return Err(InstallError::InvalidPayload(format!(
            "absolute payload entry path `{raw}` is forbidden"
        )));
    }
    let mut clean = PathBuf::new();
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => clean.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(InstallError::InvalidPayload(format!(
                    "traversal in payload entry path `{raw}`"
                )));
            }
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(InstallError::InvalidPayload(
            "empty normalized payload path".to_owned(),
        ));
    }
    Ok(clean)
}

/// Packs `entries` into a deterministic deflate-compressed `.zip` archive at `out_zip`.
pub fn pack_payload_zip(
    entries: &[PayloadPackEntry],
    out_zip: &Path,
) -> Result<String, InstallError> {
    if entries.is_empty() || entries.len() > MAX_PAYLOAD_FILES {
        return Err(InstallError::InvalidPayload(format!(
            "payload entry count {} outside 1..={MAX_PAYLOAD_FILES}",
            entries.len()
        )));
    }
    if let Some(parent) = out_zip.parent() {
        fs::create_dir_all(parent)?;
    }

    let tmp_path = out_zip.with_extension("zip.tmp");
    {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)?;
        let mut writer = ZipWriter::new(file);

        for entry in entries {
            let _ = validate_relative_payload_path(&entry.relative_path)?;
            let data = fs::read(&entry.source_path)?;
            if data.len() as u64 > MAX_SINGLE_FILE_BYTES {
                return Err(InstallError::InvalidPayload(format!(
                    "entry `{}` exceeds {MAX_SINGLE_FILE_BYTES} bytes",
                    entry.relative_path
                )));
            }
            let mode = if entry.executable { 0o755 } else { 0o644 };
            let opts = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Deflated)
                .unix_permissions(mode);
            writer
                .start_file(&entry.relative_path, opts)
                .map_err(|e| InstallError::InvalidPayload(e.to_string()))?;
            writer.write_all(&data)?;
        }

        writer
            .finish()
            .map_err(|e| InstallError::InvalidPayload(e.to_string()))?;
    }
    fs::rename(&tmp_path, out_zip)?;
    sha256_hex_of_file(out_zip)
}

/// Appends `payload_zip` + 52-byte verified trailer onto `installer_exe` to produce `out_exe`.
pub fn append_embedded_payload(
    installer_exe: &Path,
    payload_zip: &Path,
    out_exe: &Path,
) -> Result<(), InstallError> {
    let exe_bytes = fs::read(installer_exe)?;
    let zip_bytes = fs::read(payload_zip)?;
    if zip_bytes.len() as u64 > MAX_PAYLOAD_ZIP_BYTES {
        return Err(InstallError::InvalidPayload(format!(
            "payload zip exceeds {MAX_PAYLOAD_ZIP_BYTES} bytes"
        )));
    }
    if let Some(parent) = out_exe.parent() {
        fs::create_dir_all(parent)?;
    }

    let digest: [u8; 32] = Sha256::digest(&zip_bytes).into();
    let len_u64 = zip_bytes.len() as u64;

    let tmp_path = out_exe.with_extension("exe.tmp");
    {
        let mut out = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp_path)?;
        out.write_all(&exe_bytes)?;
        out.write_all(&zip_bytes)?;
        out.write_all(PAYLOAD_TRAILER_MAGIC)?;
        out.write_all(&len_u64.to_le_bytes())?;
        out.write_all(&digest)?;
        out.sync_all()?;
    }
    set_executable_if_unix(&tmp_path, true)?;
    fs::rename(&tmp_path, out_exe)?;
    Ok(())
}

/// Reads and SHA-256-verifies an embedded payload trailer from `exe_path`, returning `Ok(None)` if absent.
pub fn read_embedded_payload_zip(exe_path: &Path) -> Result<Option<Vec<u8>>, InstallError> {
    let mut file = File::open(exe_path)?;
    let total_len = file.metadata()?.len();
    if total_len < PAYLOAD_FOOTER_LEN as u64 {
        return Ok(None);
    }

    file.seek(SeekFrom::End(-(PAYLOAD_FOOTER_LEN as i64)))?;
    let mut footer = [0u8; PAYLOAD_FOOTER_LEN];
    file.read_exact(&mut footer)?;

    if &footer[0..12] != PAYLOAD_TRAILER_MAGIC {
        return Ok(None);
    }

    let payload_len = u64::from_le_bytes(footer[12..20].try_into().unwrap());
    if payload_len == 0
        || payload_len > MAX_PAYLOAD_ZIP_BYTES
        || payload_len + (PAYLOAD_FOOTER_LEN as u64) > total_len
    {
        return Err(InstallError::InvalidPayload(
            "embedded payload length out of bounds".to_owned(),
        ));
    }

    let start = total_len - (PAYLOAD_FOOTER_LEN as u64) - payload_len;
    file.seek(SeekFrom::Start(start))?;
    let payload_usize = usize::try_from(payload_len).map_err(|_| {
        InstallError::InvalidPayload("payload exceeds addressable memory".to_owned())
    })?;
    let mut zip_bytes = vec![0u8; payload_usize];
    file.read_exact(&mut zip_bytes)?;

    let actual_digest: [u8; 32] = Sha256::digest(&zip_bytes).into();
    if actual_digest != footer[20..52] {
        return Err(InstallError::InvalidPayload(
            "embedded payload failed SHA-256 integrity check".to_owned(),
        ));
    }
    Ok(Some(zip_bytes))
}

/// Resolves `source` automatically (`EmbeddedSelf`, else sibling `payload.zip` or `payload/` dir).
pub fn resolve_default_payload_source(
    current_exe: Option<&Path>,
) -> Result<PayloadSource, InstallError> {
    if let Some(exe) = current_exe {
        if read_embedded_payload_zip(exe)?.is_some() {
            return Ok(PayloadSource::EmbeddedSelf);
        }
        if let Some(dir) = exe.parent() {
            let zip_sibling = dir.join("payload.zip");
            if zip_sibling.is_file() {
                return Ok(PayloadSource::ZipFile(zip_sibling));
            }
            let dir_sibling = dir.join("payload");
            if dir_sibling.is_dir() {
                return Ok(PayloadSource::Directory(dir_sibling));
            }
        }
    }
    Err(InstallError::InvalidPayload(
        "no embedded payload, sibling `payload.zip`, or `payload/` directory found".to_owned(),
    ))
}

/// Extracts and verifies `source` into `staging_dir`, returning sorted [`InstalledFileRecord`]s.
pub fn extract_payload_verified(
    source: &PayloadSource,
    staging_dir: &Path,
    self_exe_path: Option<&Path>,
) -> Result<Vec<InstalledFileRecord>, InstallError> {
    fs::create_dir_all(staging_dir)?;
    match source {
        PayloadSource::EmbeddedSelf => {
            let exe = self_exe_path.ok_or_else(|| {
                InstallError::InvalidPayload("current executable path unavailable".to_owned())
            })?;
            let zip_bytes = read_embedded_payload_zip(exe)?.ok_or_else(|| {
                InstallError::InvalidPayload("no embedded payload present in executable".to_owned())
            })?;
            extract_zip_reader(Cursor::new(zip_bytes), staging_dir)
        }
        PayloadSource::ZipFile(path) => {
            let meta = fs::symlink_metadata(path)?;
            if meta.file_type().is_symlink() {
                return Err(InstallError::UnsafePath(format!(
                    "payload zip `{}` must not be a symlink",
                    path.display()
                )));
            }
            if meta.len() > MAX_PAYLOAD_ZIP_BYTES {
                return Err(InstallError::InvalidPayload(format!(
                    "payload zip `{}` exceeds {MAX_PAYLOAD_ZIP_BYTES} bytes",
                    path.display()
                )));
            }
            let file = File::open(path)?;
            extract_zip_reader(file, staging_dir)
        }
        PayloadSource::Directory(dir) => copy_directory_payload(dir, dir, staging_dir),
    }
}

fn extract_zip_reader<R: Read + Seek>(
    reader: R,
    staging_dir: &Path,
) -> Result<Vec<InstalledFileRecord>, InstallError> {
    let mut archive =
        ZipArchive::new(reader).map_err(|e| InstallError::InvalidPayload(e.to_string()))?;
    if archive.is_empty() || archive.len() > MAX_PAYLOAD_FILES {
        return Err(InstallError::InvalidPayload(format!(
            "payload archive contains {} entries (expected 1..={MAX_PAYLOAD_FILES})",
            archive.len()
        )));
    }

    let mut records = Vec::with_capacity(archive.len());
    for i in 0..archive.len() {
        let mut entry = archive
            .by_index(i)
            .map_err(|e| InstallError::InvalidPayload(e.to_string()))?;
        if entry.is_dir() {
            continue;
        }
        let rel_str = entry
            .name()
            .map_err(|e| InstallError::InvalidPayload(e.to_string()))?
            .into_owned();
        if entry.size() > MAX_SINGLE_FILE_BYTES {
            return Err(InstallError::InvalidPayload(format!(
                "payload entry `{rel_str}` exceeds {MAX_SINGLE_FILE_BYTES} bytes"
            )));
        }

        let rel_path = validate_relative_payload_path(&rel_str)?;
        let dest = staging_dir.join(&rel_path);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }

        let executable = entry.unix_mode().is_some_and(|mode| (mode & 0o111) != 0)
            || is_executable_payload_rel_path(&rel_str);

        let mut buf = Vec::new();
        let mut limited = (&mut entry).take(MAX_SINGLE_FILE_BYTES + 1);
        limited.read_to_end(&mut buf)?;
        if buf.len() as u64 > MAX_SINGLE_FILE_BYTES {
            return Err(InstallError::InvalidPayload(format!(
                "decompressed payload entry `{rel_str}` exceeds {MAX_SINGLE_FILE_BYTES} bytes"
            )));
        }

        fs::write(&dest, &buf)?;
        set_executable_if_unix(&dest, executable)?;

        records.push(InstalledFileRecord {
            relative_path: rel_str,
            size_bytes: buf.len() as u64,
            sha256_hex: hex::encode(Sha256::digest(&buf)),
            executable,
        });
    }

    records.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(records)
}

fn copy_directory_payload(
    base_dir: &Path,
    current_dir: &Path,
    staging_dir: &Path,
) -> Result<Vec<InstalledFileRecord>, InstallError> {
    let meta = fs::symlink_metadata(current_dir)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(InstallError::UnsafePath(format!(
            "payload source `{}` must be a real directory",
            current_dir.display()
        )));
    }
    let mut records = Vec::new();
    collect_dir_entries(base_dir, current_dir, staging_dir, &mut records)?;
    if records.is_empty() {
        return Err(InstallError::InvalidPayload(format!(
            "payload directory `{}` contains no files",
            base_dir.display()
        )));
    }
    records.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(records)
}

fn collect_dir_entries(
    base_dir: &Path,
    current_dir: &Path,
    staging_dir: &Path,
    records: &mut Vec<InstalledFileRecord>,
) -> Result<(), InstallError> {
    for entry_res in fs::read_dir(current_dir)? {
        let entry = entry_res?;
        let path = entry.path();
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_symlink() {
            return Err(InstallError::UnsafePath(format!(
                "symlink `{}` forbidden inside payload directory",
                path.display()
            )));
        }
        if meta.is_dir() {
            collect_dir_entries(base_dir, &path, staging_dir, records)?;
            continue;
        }
        if records.len() >= MAX_PAYLOAD_FILES {
            return Err(InstallError::InvalidPayload(format!(
                "payload file count exceeds {MAX_PAYLOAD_FILES}"
            )));
        }
        let rel = path
            .strip_prefix(base_dir)
            .map_err(|e| InstallError::InvalidPayload(e.to_string()))?;
        let rel_str = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/");
        let clean_rel = validate_relative_payload_path(&rel_str)?;
        let bytes = fs::read(&path)?;
        if bytes.len() as u64 > MAX_SINGLE_FILE_BYTES {
            return Err(InstallError::InvalidPayload(format!(
                "payload file `{rel_str}` exceeds {MAX_SINGLE_FILE_BYTES} bytes"
            )));
        }
        let dest = staging_dir.join(&clean_rel);
        if let Some(parent) = dest.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&dest, &bytes)?;
        let executable = is_executable_file(&path, &meta);
        set_executable_if_unix(&dest, executable)?;
        records.push(InstalledFileRecord {
            relative_path: rel_str,
            size_bytes: bytes.len() as u64,
            sha256_hex: hex::encode(Sha256::digest(&bytes)),
            executable,
        });
    }
    Ok(())
}

/// Computes lowercase SHA-256 hex digest of `path`.
pub fn sha256_hex_of_file(path: &Path) -> Result<String, InstallError> {
    let bytes = fs::read(path)?;
    Ok(hex::encode(Sha256::digest(&bytes)))
}

fn is_executable_payload_rel_path(rel_str: &str) -> bool {
    let file_name = rel_str.rsplit('/').next().unwrap_or(rel_str);
    file_name.ends_with(".exe")
        || file_name.ends_with(".sh")
        || matches!(
            file_name,
            "rocx"
                | "rocx-pro"
                | "rocx-cli"
                | "rocx-pro-cli"
                | "rocx-sandbox-worker"
                | "rocx-installer"
        )
}

#[cfg(unix)]
fn is_executable_file(_path: &Path, meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    (meta.permissions().mode() & 0o111) != 0
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path, _meta: &fs::Metadata) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
}

#[cfg(unix)]
fn set_executable_if_unix(path: &Path, executable: bool) -> Result<(), InstallError> {
    use std::os::unix::fs::PermissionsExt as _;
    let mode = if executable { 0o755 } else { 0o644 };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

#[cfg(not(unix))]
fn set_executable_if_unix(_path: &Path, _executable: bool) -> Result<(), InstallError> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;
    use std::time::{SystemTime, UNIX_EPOCH};

    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::{
        PayloadPackEntry, PayloadSource, append_embedded_payload, extract_payload_verified,
        pack_payload_zip, read_embedded_payload_zip, resolve_default_payload_source,
        validate_relative_payload_path,
    };

    fn temp_root(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rocx-install-payload-{label}-{nanos}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn packs_embeds_verifies_and_extracts_payload() {
        let root = temp_root("roundtrip");
        let src_dir = root.join("src");
        std::fs::create_dir_all(&src_dir).unwrap();
        let bin_file = src_dir.join("rocx.exe");
        let lic_file = src_dir.join("LICENSE");
        std::fs::write(&bin_file, b"MZ-rocx-binary").unwrap();
        std::fs::write(&lic_file, b"MIT License").unwrap();

        let zip_path = root.join("payload.zip");
        let zip_sha = pack_payload_zip(
            &[
                PayloadPackEntry {
                    relative_path: "rocx.exe".to_owned(),
                    source_path: bin_file,
                    executable: true,
                },
                PayloadPackEntry {
                    relative_path: "docs/LICENSE".to_owned(),
                    source_path: lic_file,
                    executable: false,
                },
            ],
            &zip_path,
        )
        .expect("pack payload zip");
        assert_eq!(zip_sha.len(), 64);

        let stub_exe = root.join("stub-installer.exe");
        std::fs::write(&stub_exe, b"MZ-installer-stub").unwrap();
        assert_eq!(read_embedded_payload_zip(&stub_exe).unwrap(), None);

        let bundled_exe = root.join("rocx-setup.exe");
        append_embedded_payload(&stub_exe, &zip_path, &bundled_exe).unwrap();

        let resolved = resolve_default_payload_source(Some(&bundled_exe)).unwrap();
        assert_eq!(resolved, PayloadSource::EmbeddedSelf);

        let staging = root.join("staging");
        let records =
            extract_payload_verified(&PayloadSource::EmbeddedSelf, &staging, Some(&bundled_exe))
                .expect("extract embedded payload");
        assert_eq!(records.len(), 2);
        assert_eq!(records[0].relative_path, "docs/LICENSE");
        assert!(!records[0].executable);
        assert_eq!(records[1].relative_path, "rocx.exe");
        assert!(records[1].executable);
        assert_eq!(
            std::fs::read(staging.join("rocx.exe")).unwrap(),
            b"MZ-rocx-binary"
        );

        // Tampering with embedded payload bytes must fail SHA-256 verification.
        let mut tampered = std::fs::read(&bundled_exe).unwrap();
        let tamper_idx = tampered.len() - 60;
        tampered[tamper_idx] ^= 0xFF;
        let tampered_exe = root.join("tampered.exe");
        std::fs::write(&tampered_exe, tampered).unwrap();
        assert!(read_embedded_payload_zip(&tampered_exe).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn rejects_zip_slip_and_bad_relative_paths() {
        assert!(validate_relative_payload_path("../evil").is_err());
        assert!(validate_relative_payload_path("/abs/file").is_err());
        assert!(validate_relative_payload_path("a\\b").is_err());
        assert!(validate_relative_payload_path("").is_err());
        assert_eq!(
            validate_relative_payload_path("Contents/MacOS/rocx").unwrap(),
            std::path::PathBuf::from("Contents/MacOS/rocx")
        );

        let root = temp_root("zipslip");
        let bad_zip = root.join("bad.zip");
        {
            let file = std::fs::File::create(&bad_zip).unwrap();
            let mut writer = ZipWriter::new(file);
            writer
                .start_file("../escape.txt", SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"boom").unwrap();
            writer.finish().unwrap();
        }
        let err =
            extract_payload_verified(&PayloadSource::ZipFile(bad_zip), &root.join("stage"), None)
                .expect_err("must reject zip slip");
        assert!(err.to_string().contains("traversal"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
