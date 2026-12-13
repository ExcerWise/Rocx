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
        .max(ratio_cap_bytes_for_part(part_id, effective_compressed, limits))
        .min(part_cap)
}

/// Uncompressed size up to which a general entry may inflate up to [`DEFLATE_MAX_RATIO`] (`4 MiB`).
///
/// Entries below `inflate_ratio_floor_bytes` are already exempt from any ratio check, so the
/// package-level amplification bound (`max_package_bytes`) is unchanged by this grace.
const SMALL_ENTRY_RATIO_GRACE_BYTES: usize = 4 * 1024 * 1024;
/// Extended grace (`24 MiB`) for `.emf`/`.wmf` metafiles (including `docProps/thumbnail.emf`),
/// which routinely contain large blank/solid bitmaps that deflate 100–500:1 in Word documents.
const METAFILE_RATIO_GRACE_BYTES: usize = 24 * 1024 * 1024;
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

fn ratio_cap_bytes_for_part(
    part_id: &PartId,
    compressed: usize,
    limits: &ResourceLimits,
) -> usize {
    let grace_cap = if is_metafile_part(part_id) {
        METAFILE_RATIO_GRACE_BYTES
    } else {
        SMALL_ENTRY_RATIO_GRACE_BYTES
    };
    ratio_cap_bytes_with_grace(compressed, limits, grace_cap)
}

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
        if err.kind() == ErrorKind::InvalidData
            && err
                .to_string()
                .contains("larger than its declared uncompressed size")
        {
            return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                format!(
                    "ZIP entry `{}` expanded past declared uncompressed size",
                    part_id.as_str()
                ),
            )));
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
        if raw_zip_name.ends_with('/') {
            continue;
        }

        let part_id = normalize_part_name(&raw_zip_name)?;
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
    data: &[u8],
    base_options: SimpleFileOptions,
) -> Result<SimpleFileOptions, StoreError> {
    let limits = &ResourceLimits::DEFAULT;
    let default_comp = measure_entry_compressed_len(data, base_options)?;
    if data.len() <= ratio_cap_bytes(default_comp, limits) {
        return Ok(base_options);
    }

    let level1_options = base_options
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1));
    let level1_comp = measure_entry_compressed_len(data, level1_options)?;
    if data.len() <= ratio_cap_bytes(level1_comp, limits) {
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
                choose_large_entry_options(data, options)?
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
mod tests {
    use std::io::{Cursor, Write};

    use rocx_contracts::{EngineError, ResourceLimits};
    use zip::write::SimpleFileOptions;
    use zip::{CompressionMethod, ZipWriter};

    use super::{
        METAFILE_RATIO_GRACE_BYTES, SMALL_ENTRY_RATIO_GRACE_BYTES, is_ole2_compound_binary,
        ratio_cap_bytes, read_zip_bounded, write_zip_deterministic,
    };
    use crate::errors::{PackageInvariantCode, StoreError};

    fn build_single_entry_zip(name: &str, payload: &[u8], method: CompressionMethod) -> Vec<u8> {
        let mut cursor = Cursor::new(Vec::new());
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().compression_method(method);
        writer.start_file(name, opts).expect("start_file");
        writer.write_all(payload).expect("write_all");
        writer.finish().expect("finish");
        cursor.into_inner()
    }

    fn patch_uncompressed_size_in_zip(bytes: &mut [u8], expected_orig: u32, patched: u32) {
        let orig_le = expected_orig.to_le_bytes();
        let patched_le = patched.to_le_bytes();

        assert_eq!(&bytes[0..4], b"PK\x03\x04", "expected local file header");
        assert_eq!(
            &bytes[22..26],
            &orig_le,
            "local header uncompressed_size mismatch"
        );
        bytes[22..26].copy_from_slice(&patched_le);

        let cd_pos = bytes
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .expect("central directory header");
        assert_eq!(
            &bytes[cd_pos + 24..cd_pos + 28],
            &orig_le,
            "central header uncompressed_size mismatch"
        );
        bytes[cd_pos + 24..cd_pos + 28].copy_from_slice(&patched_le);
    }

    fn patch_compressed_size_in_zip(bytes: &mut [u8], spoofed_compressed: u32) {
        let spoofed_le = spoofed_compressed.to_le_bytes();
        assert_eq!(&bytes[0..4], b"PK\x03\x04", "expected local file header");
        bytes[18..22].copy_from_slice(&spoofed_le);

        let cd_pos = bytes
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .expect("central directory header");
        bytes[cd_pos + 20..cd_pos + 24].copy_from_slice(&spoofed_le);
    }

    fn mark_entry_encrypted(bytes: &mut [u8]) {
        assert_eq!(&bytes[0..4], b"PK\x03\x04");
        let local_flags = u16::from_le_bytes([bytes[6], bytes[7]]) | 0x0001;
        bytes[6..8].copy_from_slice(&local_flags.to_le_bytes());

        let cd_pos = bytes
            .windows(4)
            .position(|w| w == b"PK\x01\x02")
            .expect("central directory header");
        let cd_flags = u16::from_le_bytes([bytes[cd_pos + 8], bytes[cd_pos + 9]]) | 0x0001;
        bytes[cd_pos + 8..cd_pos + 10].copy_from_slice(&cd_flags.to_le_bytes());
    }

    #[test]
    fn zip_reader_blocks_deceptive_header_bomb_and_allows_tiny_high_ratio_xml() {
        let tiny_xml = "<w:p/>".repeat(700);
        assert!(
            tiny_xml.len() > 4000
                && tiny_xml.len() < ResourceLimits::DEFAULT.inflate_ratio_floor_bytes
        );
        let tiny_zip = build_single_entry_zip(
            "word/document.xml",
            tiny_xml.as_bytes(),
            CompressionMethod::Deflated,
        );
        let pkg = read_zip_bounded(&tiny_zip, &ResourceLimits::DEFAULT)
            .expect("tiny high-ratio XML below 64 KiB floor must open");
        assert_eq!(
            pkg.get("word/document.xml").unwrap().bytes,
            tiny_xml.as_bytes()
        );

        // Above the 4 MiB small-entry grace, the configured 100:1 ratio applies again.
        let zeros = vec![0u8; 8 * 1024 * 1024];
        let ratio_bomb =
            build_single_entry_zip("word/bomb.bin", &zeros, CompressionMethod::Deflated);
        assert!(matches!(
            read_zip_bounded(&ratio_bomb, &ResourceLimits::DEFAULT),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));

        let payload = vec![b'A'; 4096];
        let mut deceptive =
            build_single_entry_zip("word/deceptive.xml", &payload, CompressionMethod::Deflated);
        patch_uncompressed_size_in_zip(&mut deceptive, payload.len() as u32, 16);
        assert_eq!(
            zip::ZipArchive::new(Cursor::new(&deceptive))
                .unwrap()
                .by_index_data(0)
                .unwrap()
                .size(),
            16
        );
        let small_limits = ResourceLimits {
            max_part_bytes: 1024,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            read_zip_bounded(&deceptive, &small_limits),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));

        let mut overstated =
            build_single_entry_zip("word/overstated.xml", &payload, CompressionMethod::Deflated);
        patch_uncompressed_size_in_zip(&mut overstated, payload.len() as u32, 1_000_000_000);
        assert!(matches!(
            read_zip_bounded(&overstated, &small_limits),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));

        // Spoofed compressed_size = 3_000_000 on a small ZIP expanding to 8 MiB must fail
        // against clamped remaining archive bytes without buffering up to max_part_bytes.
        let large_zeros = vec![0u8; 8 * 1024 * 1024];
        let mut spoofed_comp = build_single_entry_zip(
            "word/spoofed.xml",
            &large_zeros,
            CompressionMethod::Deflated,
        );
        assert!(spoofed_comp.len() < 16 * 1024);
        patch_compressed_size_in_zip(&mut spoofed_comp, 3_000_000);
        assert_eq!(
            zip::ZipArchive::new(Cursor::new(&spoofed_comp))
                .unwrap()
                .by_index_data(0)
                .unwrap()
                .compressed_size(),
            3_000_000
        );
        assert!(matches!(
            read_zip_bounded(&spoofed_comp, &ResourceLimits::DEFAULT),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));
    }

    #[test]
    fn ratio_guard_grants_deflate_max_grace_to_small_entries_only() {
        let limits = ResourceLimits::DEFAULT;
        // Small entry: DEFLATE maximum ratio wins over the configured 100:1.
        assert_eq!(ratio_cap_bytes(1_000, &limits), 1_032_000);
        // Grace is capped at 4 MiB for general entries.
        assert_eq!(ratio_cap_bytes(10_000, &limits), 4 * 1024 * 1024);
        // Large entry: configured ratio dominates.
        assert_eq!(ratio_cap_bytes(100_000, &limits), 10_000_000);
        // Zero compressed size is treated as one byte.
        assert_eq!(ratio_cap_bytes(0, &limits), 1_032);
        // A more permissive configured ratio is never reduced by the grace.
        let lenient = ResourceLimits {
            max_inflate_ratio: 10_000,
            ..ResourceLimits::DEFAULT
        };
        assert_eq!(ratio_cap_bytes(1_000, &lenient), 10_000_000);

        // A ~1 MiB highly compressible metafile-like payload (ratio far above 100:1) opens.
        let zeros = vec![0u8; 1024 * 1024];
        let emf_like =
            build_single_entry_zip("word/media/image1.emf", &zeros, CompressionMethod::Deflated);
        let pkg = read_zip_bounded(&emf_like, &limits).expect("small high-ratio media opens");
        assert_eq!(
            pkg.get("word/media/image1.emf").unwrap().bytes.len(),
            zeros.len()
        );

        // Boundary: 4 MiB general entry opens; >4 MiB non-metafile high-ratio entry is rejected.
        let at_grace = vec![0u8; SMALL_ENTRY_RATIO_GRACE_BYTES];
        let at_zip =
            build_single_entry_zip("word/media/at.bin", &at_grace, CompressionMethod::Deflated);
        assert!(read_zip_bounded(&at_zip, &limits).is_ok());
        let over_grace = vec![0u8; SMALL_ENTRY_RATIO_GRACE_BYTES + 64 * 1024];
        let over_zip = build_single_entry_zip(
            "word/media/over.bin",
            &over_grace,
            CompressionMethod::Deflated,
        );
        assert!(matches!(
            read_zip_bounded(&over_zip, &limits),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));

        // Metafile parts (.emf/.wmf) permit up to 24 MiB high-ratio payloads (e.g. thumbnail.emf).
        let big_emf = vec![0u8; 17 * 1024 * 1024];
        let emf_zip = build_single_entry_zip(
            "docProps/thumbnail.emf",
            &big_emf,
            CompressionMethod::Deflated,
        );
        assert!(read_zip_bounded(&emf_zip, &limits).is_ok());
        let over_emf = vec![0u8; METAFILE_RATIO_GRACE_BYTES + 64 * 1024];
        let over_emf_zip = build_single_entry_zip(
            "docProps/over.emf",
            &over_emf,
            CompressionMethod::Deflated,
        );
        assert!(matches!(
            read_zip_bounded(&over_emf_zip, &limits),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));
    }

    #[test]
    fn rejects_ole2_encrypted_docx_and_case_folded_duplicate_zip_entries() {
        let ole2 = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1padding";
        assert!(is_ole2_compound_binary(ole2));
        assert!(matches!(
            read_zip_bounded(ole2, &ResourceLimits::DEFAULT),
            Err(StoreError::Contract(
                EngineError::EncryptedDocumentUnsupported
            ))
        ));

        let mut encrypted =
            build_single_entry_zip("word/document.xml", b"<a/>", CompressionMethod::Stored);
        mark_entry_encrypted(&mut encrypted);
        assert!(matches!(
            read_zip_bounded(&encrypted, &ResourceLimits::DEFAULT),
            Err(StoreError::Contract(
                EngineError::EncryptedDocumentUnsupported
            ))
        ));

        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            writer.start_file("word/Document.xml", opts).unwrap();
            writer.write_all(b"<a/>").unwrap();
            writer.start_file("word/document.xml", opts).unwrap();
            writer.write_all(b"<b/>").unwrap();
            writer.finish().unwrap();
        }
        assert!(matches!(
            read_zip_bounded(&cursor.into_inner(), &ResourceLimits::DEFAULT),
            Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::DuplicatePartName,
                ..
            })
        ));

        let deterministic_a = write_zip_deterministic(&[
            ("word/document.xml".to_owned(), b"<a/>".as_slice()),
            ("[Content_Types].xml".to_owned(), b"<Types/>".as_slice()),
        ])
        .expect("deterministic zip write");
        let deterministic_b = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), b"<Types/>".as_slice()),
            ("word/document.xml".to_owned(), b"<a/>".as_slice()),
        ])
        .expect("deterministic zip write");
        assert_eq!(deterministic_a, deterministic_b);
    }

    #[test]
    fn enforces_entry_count_package_bytes_traversal_and_directory_skip() {
        let mut cursor = Cursor::new(Vec::new());
        {
            let mut writer = ZipWriter::new(&mut cursor);
            let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
            writer.add_directory("word/", opts).unwrap();
            writer.start_file("word/media/My Image.png", opts).unwrap();
            writer.write_all(b"pngbytes").unwrap();
            writer.start_file("word/document.xml", opts).unwrap();
            writer.write_all(b"<w:document/>").unwrap();
            writer.finish().unwrap();
        }
        let pkg = read_zip_bounded(&cursor.into_inner(), &ResourceLimits::DEFAULT).unwrap();
        assert_eq!(pkg.len(), 2);
        let img = pkg.get("word/media/My%20Image.png").unwrap();
        assert_eq!(img.raw_zip_name, "word/media/My Image.png");
        assert_eq!(img.bytes, b"pngbytes");

        let one_entry_cap = ResourceLimits {
            max_package_entries: 1,
            ..ResourceLimits::DEFAULT
        };
        let two_files = write_zip_deterministic(&[
            ("a.xml".to_owned(), b"<a/>".as_slice()),
            ("b.xml".to_owned(), b"<b/>".as_slice()),
        ])
        .unwrap();
        assert!(matches!(
            read_zip_bounded(&two_files, &one_entry_cap),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));

        let tiny_pkg_cap = ResourceLimits {
            max_package_bytes: 5,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            read_zip_bounded(&two_files, &tiny_pkg_cap),
            Err(StoreError::Contract(EngineError::ResourceLimitExceeded(_)))
        ));

        let traversal = build_single_entry_zip("../evil.xml", b"<x/>", CompressionMethod::Stored);
        assert!(matches!(
            read_zip_bounded(&traversal, &ResourceLimits::DEFAULT),
            Err(StoreError::BadPartName(_))
        ));
    }

    #[test]
    fn write_zip_deterministic_keeps_large_compressible_entry_readable_under_default_ratio_limit() {
        let payload = vec![0u8; 5 * 1024 * 1024];
        let zip = write_zip_deterministic(&[("word/media/large.emf".to_owned(), &payload)])
            .expect("write deterministic 5 MiB payload");
        let pkg = read_zip_bounded(&zip, &ResourceLimits::DEFAULT)
            .expect("read_zip_bounded must accept 5 MiB payload written by write_zip_deterministic");
        let entry = pkg
            .get("word/media/large.emf")
            .expect("large.emf entry present");
        assert_eq!(entry.bytes.len(), payload.len());
        assert_eq!(entry.bytes, payload);
    }
}
