#![forbid(unsafe_code)]

//! Verified zip payload packing, self-contained executable trailer embedding, and safe extraction.

use std::fs::{self, File, OpenOptions};
use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::backend::InstallProgressEvent;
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
    if let Some(parent) = out_zip.parent()
        && !parent.as_os_str().is_empty()
    {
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
    if let Some(parent) = out_exe.parent()
        && !parent.as_os_str().is_empty()
    {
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

// Authenticode stores its certificate table outside the hashed image. Never
// interpret bytes in that table as an installer footer. This only locates
// the payload; publisher trust is checked separately by the OS.
fn certificate_offset(file: &mut File, len: u64) -> Result<Option<u64>, InstallError> {
    if len < 64 {
        return Ok(None);
    }
    let mut dos = [0; 64];
    file.read_exact(&mut dos)?;
    if &dos[..2] != b"MZ" {
        return Ok(None);
    }
    let pe = u64::from(u32::from_le_bytes(dos[60..64].try_into().unwrap()));
    if pe + 26 > len {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(pe))?;
    let mut header = [0; 26];
    file.read_exact(&mut header)?;
    if &header[..4] != b"PE\0\0" {
        return Ok(None);
    }
    let directory = match u16::from_le_bytes([header[24], header[25]]) {
        0x10b => 96_u64,
        0x20b => 112,
        _ => return Ok(None),
    };
    let optional_size = u64::from(u16::from_le_bytes([header[20], header[21]]));
    if optional_size < directory + 40 || pe + 24 + optional_size > len {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(pe + 24 + directory + 32))?;
    let mut entry = [0; 8];
    file.read_exact(&mut entry)?;
    let start = u64::from(u32::from_le_bytes(entry[..4].try_into().unwrap()));
    let size = u64::from(u32::from_le_bytes(entry[4..].try_into().unwrap()));
    if start == 0 && size == 0 {
        return Ok(None);
    }
    if start < pe + 24 + optional_size || start % 8 != 0 || size < 8 || start + size != len {
        return Err(InstallError::InvalidPayload(
            "invalid PE certificate bounds".into(),
        ));
    }
    Ok(Some(start))
}

/// Reads and SHA-256-verifies an embedded payload trailer from `exe_path`, returning `Ok(None)` if absent.
pub fn read_embedded_payload_zip(exe_path: &Path) -> Result<Option<Vec<u8>>, InstallError> {
    let mut file = File::open(exe_path)?;
    let total_len = file.metadata()?.len();
    if total_len < PAYLOAD_FOOTER_LEN as u64 {
        return Ok(None);
    }

    let cert = certificate_offset(&mut file, total_len)?;
    let mut total_len = cert.unwrap_or(total_len);
    if total_len < PAYLOAD_FOOTER_LEN as u64 {
        return Ok(None);
    }
    let mut footer = [0u8; PAYLOAD_FOOTER_LEN];
    for padding in 0..=7 {
        let Some(footer_pos) = total_len.checked_sub(PAYLOAD_FOOTER_LEN as u64) else {
            return Ok(None);
        };
        file.seek(SeekFrom::Start(footer_pos))?;
        file.read_exact(&mut footer)?;
        if &footer[..12] == PAYLOAD_TRAILER_MAGIC
            || cert.is_none()
            || padding == 7
            || footer[PAYLOAD_FOOTER_LEN - 1] != 0
        {
            break;
        }
        total_len -= 1;
    }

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
    extract_payload_verified_with_progress(source, staging_dir, self_exe_path, 1, 1, &mut |_| {})
}

/// Extracts and verifies `source` into `staging_dir`, emitting per-file [`InstallProgressEvent`]s.
pub fn extract_payload_verified_with_progress(
    source: &PayloadSource,
    staging_dir: &Path,
    self_exe_path: Option<&Path>,
    step: u8,
    total_steps: u8,
    progress: &mut dyn FnMut(InstallProgressEvent),
) -> Result<Vec<InstalledFileRecord>, InstallError> {
    fs::create_dir_all(staging_dir)?;
    match source {
        PayloadSource::EmbeddedSelf => {
            let exe = self_exe_path.ok_or_else(|| {
                InstallError::InvalidPayload("current executable path unavailable".to_owned())
            })?;
            progress(InstallProgressEvent::phase(
                step,
                total_steps,
                "Verifying embedded payload",
            ));
            let zip_bytes = read_embedded_payload_zip(exe)?.ok_or_else(|| {
                InstallError::InvalidPayload("no embedded payload present in executable".to_owned())
            })?;
            extract_zip_reader(
                Cursor::new(zip_bytes),
                staging_dir,
                step,
                total_steps,
                progress,
            )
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
            extract_zip_reader(file, staging_dir, step, total_steps, progress)
        }
        PayloadSource::Directory(dir) => {
            copy_directory_payload_with_progress(dir, dir, staging_dir, step, total_steps, progress)
        }
    }
}

fn extract_zip_reader<R: Read + Seek>(
    reader: R,
    staging_dir: &Path,
    step: u8,
    total_steps: u8,
    progress: &mut dyn FnMut(InstallProgressEvent),
) -> Result<Vec<InstalledFileRecord>, InstallError> {
    let mut archive =
        ZipArchive::new(reader).map_err(|e| InstallError::InvalidPayload(e.to_string()))?;
    if archive.is_empty() || archive.len() > MAX_PAYLOAD_FILES {
        return Err(InstallError::InvalidPayload(format!(
            "payload archive contains {} entries (expected 1..={MAX_PAYLOAD_FILES})",
            archive.len()
        )));
    }

    let mut total_files = 0u64;
    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| InstallError::InvalidPayload(e.to_string()))?;
        if !entry.is_dir() {
            total_files += 1;
        }
    }

    let mut records = Vec::with_capacity(archive.len());
    let mut done = 0u64;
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

        done += 1;
        progress(
            InstallProgressEvent::phase(step, total_steps, "Extracting application files")
                .with_item_progress(done, total_files, rel_str.clone()),
        );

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
            sha256_hex: const_hex::encode(Sha256::digest(&buf)),
            executable,
        });
    }

    records.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    Ok(records)
}

#[allow(dead_code)]
fn copy_directory_payload(
    base_dir: &Path,
    current_dir: &Path,
    staging_dir: &Path,
) -> Result<Vec<InstalledFileRecord>, InstallError> {
    copy_directory_payload_with_progress(base_dir, current_dir, staging_dir, 1, 1, &mut |_| {})
}

fn copy_directory_payload_with_progress(
    base_dir: &Path,
    current_dir: &Path,
    staging_dir: &Path,
    step: u8,
    total_steps: u8,
    progress: &mut dyn FnMut(InstallProgressEvent),
) -> Result<Vec<InstalledFileRecord>, InstallError> {
    let meta = fs::symlink_metadata(current_dir)?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return Err(InstallError::UnsafePath(format!(
            "payload source `{}` must be a real directory",
            current_dir.display()
        )));
    }
    let mut entries = Vec::new();
    collect_dir_file_paths(base_dir, current_dir, &mut entries)?;
    if entries.is_empty() {
        return Err(InstallError::InvalidPayload(format!(
            "payload directory `{}` contains no files",
            base_dir.display()
        )));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let total = entries.len() as u64;
    let mut records = Vec::with_capacity(entries.len());
    for (idx, (rel_str, path, meta)) in entries.into_iter().enumerate() {
        let clean_rel = validate_relative_payload_path(&rel_str)?;
        progress(
            InstallProgressEvent::phase(step, total_steps, "Copying application files")
                .with_item_progress((idx + 1) as u64, total, rel_str.clone()),
        );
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
            sha256_hex: const_hex::encode(Sha256::digest(&bytes)),
            executable,
        });
    }
    Ok(records)
}

fn collect_dir_file_paths(
    base_dir: &Path,
    current_dir: &Path,
    files: &mut Vec<(String, PathBuf, fs::Metadata)>,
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
            collect_dir_file_paths(base_dir, &path, files)?;
            continue;
        }
        if files.len() >= MAX_PAYLOAD_FILES {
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
        files.push((rel_str, path, meta));
    }
    Ok(())
}

/// Computes lowercase SHA-256 hex digest of `path`.
pub fn sha256_hex_of_file(path: &Path) -> Result<String, InstallError> {
    let bytes = fs::read(path)?;
    Ok(const_hex::encode(Sha256::digest(&bytes)))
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
                | "rocx-pro-mip-bridge"
                | "rocx-pro-installer"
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
mod tests;
