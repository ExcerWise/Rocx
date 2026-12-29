use std::collections::{HashMap, HashSet};
use std::io::{Cursor, ErrorKind, Read, Write};

use rocx_contracts::{EngineError, PartId, ResourceLimits};
use zip::result::ZipError;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, System, ZipArchive, ZipWriter};

use crate::errors::{PackageInvariantCode, StoreError};
use crate::opc_names::{normalize_part_name, part_name_key};

const OLE2_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const PREALLOC_CAP_BYTES: usize = 64 * 1024;

/// Single decompressed entry extracted from an OPC ZIP package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawZipEntry {
    /// Canonical normalized OPC part name (spaces encoded as `%20`, no leading `/`).
    pub part_id: PartId,
    /// ASCII-lowercased canonical lookup key.
    pub key: String,
    /// Original entry name stored inside the ZIP archive.
    pub raw_zip_name: String,
    /// Decompressed entry bytes.
    pub bytes: Vec<u8>,
}

/// Bounded in-memory representation of a decoded OPC ZIP archive.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RawZipPackage {
    /// Extracted entries in archive order.
    pub entries: Vec<RawZipEntry>,
    by_key: HashMap<String, usize>,
    total_bytes: usize,
}

impl RawZipPackage {
    /// Returns the number of file entries in the archive.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Returns `true` when the archive has no file entries.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks up an entry by OPC part name (ASCII case-insensitive).
    #[must_use]
    pub fn get(&self, part_name: &str) -> Option<&RawZipEntry> {
        let idx = *self.by_key.get(&part_name_key(part_name))?;
        self.entries.get(idx)
    }

    /// Looks up an entry by validated [`PartId`] (ASCII case-insensitive).
    #[must_use]
    pub fn get_by_part_id(&self, part_id: &PartId) -> Option<&RawZipEntry> {
        self.get(part_id.as_str())
    }

    /// Returns `true` when the archive contains `part_name` (ASCII case-insensitive).
    #[must_use]
    pub fn contains(&self, part_name: &str) -> bool {
        self.by_key.contains_key(&part_name_key(part_name))
    }

    /// Total uncompressed bytes across all extracted entries.
    #[must_use]
    pub fn total_uncompressed_bytes(&self) -> usize {
        self.total_bytes
    }
}

/// Returns `true` when `bytes` begins with the OLE2 Compound Binary (`MS-OFFCRYPTO`) signature.
#[must_use]
pub fn is_ole2_compound_binary(bytes: &[u8]) -> bool {
    bytes.starts_with(&OLE2_MAGIC)
}

fn map_zip_error(err: ZipError) -> StoreError {
    match err {
        ZipError::InvalidPassword => {
            StoreError::Contract(EngineError::EncryptedDocumentUnsupported)
        }
        ZipError::UnsupportedArchive(msg)
            if msg == ZipError::PASSWORD_REQUIRED
                || msg.contains("Password")
                || msg.contains("encrypt") =>
        {
            StoreError::Contract(EngineError::EncryptedDocumentUnsupported)
        }
        other => StoreError::Zip(other.to_string()),
    }
}

fn streaming_entry_cap(
    part_id: &PartId,
    effective_compressed: usize,
    part_cap: usize,
    limits: &ResourceLimits,
) -> usize {
    limits
        .inflate_ratio_floor_bytes
        .max(ratio_cap_bytes_for_part(
            part_id,
            effective_compressed,
            limits,
        ))
        .min(part_cap)
}

/// Uncompressed size up to which a general entry may inflate up to [`DEFLATE_MAX_RATIO`] (`4 MiB`).
///
/// Entries below `inflate_ratio_floor_bytes` are already exempt from any ratio check, so the
/// package-level amplification bound (`max_package_bytes`) is unchanged by this grace.
const SMALL_ENTRY_RATIO_GRACE_BYTES: usize = 4 * 1024 * 1024;
/// Extended grace (`64 MiB`) for `.emf`/`.wmf` metafiles (including `docProps/thumbnail.emf`),
/// which routinely contain large blank/solid bitmaps that deflate 100–500:1 in Word documents.
const METAFILE_RATIO_GRACE_BYTES: usize = 64 * 1024 * 1024;
/// Theoretical maximum DEFLATE compression ratio; honest streams never exceed about 1032:1.
const DEFLATE_MAX_RATIO: usize = 1_032;

fn is_metafile_part(part_id: &PartId) -> bool {
    let lower = part_id.as_str().to_ascii_lowercase();
    lower.ends_with(".emf") || lower.ends_with(".wmf")
}

/// Maximum uncompressed bytes allowed for an entry of `compressed` bytes by the ratio guard.
///
/// The configured `max_inflate_ratio` always applies; small entries additionally get up to
/// [`DEFLATE_MAX_RATIO`], capped at [`SMALL_ENTRY_RATIO_GRACE_BYTES`] (or
/// [`METAFILE_RATIO_GRACE_BYTES`] for `.emf`/`.wmf` parts).
fn ratio_cap_bytes_with_grace(
    compressed: usize,
    limits: &ResourceLimits,
    grace_cap: usize,
) -> usize {
    let compressed = compressed.max(1);
    let configured = compressed.saturating_mul(limits.max_inflate_ratio);
    let grace = compressed
        .saturating_mul(DEFLATE_MAX_RATIO.max(limits.max_inflate_ratio))
        .min(grace_cap);
    configured.max(grace)
}

fn ratio_cap_bytes_for_part(part_id: &PartId, compressed: usize, limits: &ResourceLimits) -> usize {
    let grace_cap = if is_metafile_part(part_id) {
        METAFILE_RATIO_GRACE_BYTES
    } else {
        SMALL_ENTRY_RATIO_GRACE_BYTES
    };
    ratio_cap_bytes_with_grace(compressed, limits, grace_cap)
}

#[cfg(test)]
fn ratio_cap_bytes(compressed: usize, limits: &ResourceLimits) -> usize {
    ratio_cap_bytes_with_grace(compressed, limits, SMALL_ENTRY_RATIO_GRACE_BYTES)
}

fn read_entry_bounded<R: Read>(
    reader: R,
    part_id: &PartId,
    declared_size: usize,
    stream_cap: usize,
) -> Result<Vec<u8>, StoreError> {
    let prealloc = declared_size.min(stream_cap).min(PREALLOC_CAP_BYTES);
    let mut out = Vec::with_capacity(prealloc);
    let mut limited = reader.take((stream_cap as u64).saturating_add(1));

    if let Err(err) = limited.read_to_end(&mut out) {
        if err.kind() == ErrorKind::InvalidData {
            let msg = err.to_string();
            if msg.contains("larger than its declared uncompressed size") {
                return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                    format!(
                        "ZIP entry `{}` expanded past declared uncompressed size",
                        part_id.as_str()
                    ),
                )));
            }
            // Some third-party DOCX producers leave a stale or zero CRC-32 in the ZIP
            // header while writing an otherwise intact stream (e.g. embedded PNGs). Word
            // opens these packages; accept when the stream cleanly reached EOF at the
            // exact declared uncompressed size within bounds, then re-save with a valid CRC.
            if msg == "Invalid checksum" && out.len() == declared_size && out.len() <= stream_cap {
                return Ok(out);
            }
        }
        return Err(StoreError::Io(err.to_string()));
    }

    Ok(out)
}

fn enforce_entry_limits(
    part_id: &PartId,
    actual_len: usize,
    compressed_size: usize,
    total_bytes: usize,
    part_cap: usize,
    limits: &ResourceLimits,
) -> Result<usize, StoreError> {
    if actual_len > limits.max_part_bytes {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!(
                "ZIP part `{}` size {} exceeds max_part_bytes {}",
                part_id.as_str(),
                actual_len,
                limits.max_part_bytes
            ),
        )));
    }

    let next_total = total_bytes.saturating_add(actual_len);
    if actual_len > part_cap || next_total > limits.max_package_bytes {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!(
                "package uncompressed size exceeds max_package_bytes {}",
                limits.max_package_bytes
            ),
        )));
    }

    if actual_len >= limits.inflate_ratio_floor_bytes {
        let max_allowed = ratio_cap_bytes_for_part(part_id, compressed_size, limits);
        if actual_len > max_allowed {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!(
                    "ZIP part `{}` inflate ratio exceeds max_inflate_ratio {} (actual {}, compressed {})",
                    part_id.as_str(),
                    limits.max_inflate_ratio,
                    actual_len,
                    compressed_size
                ),
            )));
        }
    }

    Ok(next_total)
}

/// Normalizes a ZIP central-directory entry name into a canonical [`PartId`].
///
/// Third-party Windows DOCX producers occasionally emit `\` path separators inside ZIP headers
/// (e.g. `customXml\item1.xml`) while `[Content_Types].xml` and `.rels` use `/`. Safe internal
/// separators are normalized to `/` before [`normalize_part_name`] enforces all traversal, UNC,
/// drive-prefix, encoded-traversal, and segment invariants.
fn normalize_zip_entry_name(raw_zip_name: &str) -> Result<PartId, StoreError> {
    if !raw_zip_name.contains('\\') {
        return normalize_part_name(raw_zip_name);
    }
    if raw_zip_name.starts_with("\\\\") || raw_zip_name.starts_with("//") {
        return Err(StoreError::BadPartName(raw_zip_name.to_owned()));
    }
    let slashed = raw_zip_name.replace('\\', "/");
    normalize_part_name(&slashed).map_err(|_| StoreError::BadPartName(raw_zip_name.to_owned()))
}

/// Reads an OPC ZIP archive while enforcing encrypted-file rejection, path guards, and `limits`.
pub fn read_zip_bounded(
    bytes: &[u8],
    limits: &ResourceLimits,
) -> Result<RawZipPackage, StoreError> {
    if is_ole2_compound_binary(bytes) {
        return Err(StoreError::Contract(
            EngineError::EncryptedDocumentUnsupported,
        ));
    }

    let mut archive = ZipArchive::new(Cursor::new(bytes)).map_err(map_zip_error)?;
    if archive.len() > limits.max_package_entries {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!(
                "ZIP entry count {} exceeds max_package_entries {}",
                archive.len(),
                limits.max_package_entries
            ),
        )));
    }
    if archive.has_duplicate_names() {
        return Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::DuplicatePartName,
            message: "duplicate entry name in ZIP central directory".to_owned(),
        });
    }

    let mut entries = Vec::with_capacity(archive.len());
    let mut by_key = HashMap::with_capacity(archive.len());
    let mut total_bytes = 0usize;

    for idx in 0..archive.len() {
        let meta = archive.by_index_data(idx).map_err(map_zip_error)?;
        if meta.encrypted() {
            return Err(StoreError::Contract(
                EngineError::EncryptedDocumentUnsupported,
            ));
        }

        let raw_zip_name = meta.name().map_err(map_zip_error)?.into_owned();
        if raw_zip_name.ends_with('/') || raw_zip_name.ends_with('\\') {
            continue;
        }

        let part_id = normalize_zip_entry_name(&raw_zip_name)?;
        let key = part_name_key(part_id.as_str());
        if by_key.contains_key(&key) {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::DuplicatePartName,
                message: format!("duplicate OPC part `{}`", part_id.as_str()),
            });
        }

        let remaining_budget = limits.max_package_bytes.saturating_sub(total_bytes);
        let part_cap = limits.max_part_bytes.min(remaining_budget);

        let file = archive.by_index(idx).map_err(map_zip_error)?;
        if file.encrypted() {
            return Err(StoreError::Contract(
                EngineError::EncryptedDocumentUnsupported,
            ));
        }
        let data_offset = file.data_start().unwrap_or_else(|| file.header_start());
        let remaining_archive = bytes
            .len()
            .saturating_sub(usize::try_from(data_offset).unwrap_or(usize::MAX));
        let effective_compressed = usize::try_from(file.compressed_size())
            .unwrap_or(usize::MAX)
            .min(remaining_archive);
        let declared_size = usize::try_from(file.size()).unwrap_or(usize::MAX);
        let stream_cap = streaming_entry_cap(&part_id, effective_compressed, part_cap, limits);

        let data = read_entry_bounded(file, &part_id, declared_size, stream_cap)?;
        total_bytes = enforce_entry_limits(
            &part_id,
            data.len(),
            effective_compressed,
            total_bytes,
            part_cap,
            limits,
        )?;

        let entry_idx = entries.len();
        by_key.insert(key.clone(), entry_idx);
        entries.push(RawZipEntry {
            part_id,
            key,
            raw_zip_name,
            bytes: data,
        });
    }

    Ok(RawZipPackage {
        entries,
        by_key,
        total_bytes,
    })
}

fn measure_entry_compressed_len(
    data: &[u8],
    options: SimpleFileOptions,
) -> Result<usize, StoreError> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        writer.start_file("entry", options)?;
        writer.write_all(data)?;
        writer.finish()?;
    }
    let archive = ZipArchive::new(Cursor::new(cursor.get_ref())).map_err(map_zip_error)?;
    let meta = archive.by_index_data(0).map_err(map_zip_error)?;
    Ok(usize::try_from(meta.compressed_size()).unwrap_or(usize::MAX))
}

fn choose_large_entry_options(
    part_id: &PartId,
    data: &[u8],
    base_options: SimpleFileOptions,
) -> Result<SimpleFileOptions, StoreError> {
    let limits = &ResourceLimits::DEFAULT;
    let default_comp = measure_entry_compressed_len(data, base_options)?;
    if data.len() <= ratio_cap_bytes_for_part(part_id, default_comp, limits) {
        return Ok(base_options);
    }

    let level1_options = base_options
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1));
    let level1_comp = measure_entry_compressed_len(data, level1_options)?;
    if data.len() <= ratio_cap_bytes_for_part(part_id, level1_comp, limits) {
        return Ok(level1_options);
    }

    Ok(base_options
        .compression_method(CompressionMethod::Stored)
        .compression_level(None))
}

/// Writes an OPC ZIP archive deterministically with fixed timestamp, DOS system, and sorted entries.
pub fn write_zip_deterministic(entries: &[(String, &[u8])]) -> Result<Vec<u8>, StoreError> {
    let mut normalized: Vec<(String, PartId, &[u8])> = Vec::with_capacity(entries.len());
    let mut seen_keys = HashSet::with_capacity(entries.len());

    for (raw_name, data) in entries {
        let part_id = normalize_part_name(raw_name)?;
        let key = part_name_key(part_id.as_str());
        if !seen_keys.insert(key.clone()) {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::DuplicatePartName,
                message: format!("duplicate OPC part `{}` on ZIP write", part_id.as_str()),
            });
        }
        normalized.push((key, part_id, *data));
    }

    normalized.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let fixed_mtime = DateTime::from_date_and_time(1980, 1, 2, 12, 0, 0)
        .map_err(|e| StoreError::Zip(e.to_string()))?;
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .last_modified_time(fixed_mtime)
        .system(System::Dos)
        .unix_permissions(0o644);

    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        for (_, part_id, data) in normalized {
            let entry_options = if data.len() > SMALL_ENTRY_RATIO_GRACE_BYTES {
                choose_large_entry_options(&part_id, data, options)?
            } else {
                options
            };
            writer.start_file(part_id.as_str(), entry_options)?;
            writer.write_all(data)?;
        }
        writer.finish()?;
    }

    Ok(cursor.into_inner())
}

#[cfg(test)]
mod tests;
