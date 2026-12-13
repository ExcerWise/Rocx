//! Pure-Rust bounded Microsoft Compound File Binary (MS-CFB) container reader.

use std::collections::{BTreeMap, BTreeSet};

use rocx_contracts::{EngineError, ResourceLimits};

use crate::limits::{MAX_DOC_BYTES, MAX_DOC_DIR_ENTRIES, MAX_DOC_SECTORS};
use crate::{CancellationToken, IoError};

const OLE2_MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const CFB_HEADER_SIZE: usize = 512;
const DIFAT_INLINE_COUNT: usize = 109;
const DIR_ENTRY_SIZE: usize = 128;

const FREESECT: u32 = 0xFFFF_FFFF;
const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
const FATSECT: u32 = 0xFFFF_FFFD;
const DIFSECT: u32 = 0xFFFF_FFFC;
const MAX_REGULAR_SECT: u32 = 0xFFFF_FFFA;

const ENTRY_TYPE_ROOT: u8 = 5;
const ENTRY_TYPE_STREAM: u8 = 2;

/// Parsed MS-CFB directory stream descriptor.
#[derive(Debug, Clone)]
pub(crate) struct CfbDirEntry {
    pub(crate) name_lower: String,
    pub(crate) obj_type: u8,
    pub(crate) start_sector: u32,
    pub(crate) stream_size: u64,
}

/// Bounded in-memory MS-CFB (OLE2) container reader.
pub(crate) struct CfbFile<'a> {
    data: &'a [u8],
    sector_size: usize,
    mini_sector_size: usize,
    mini_cutoff: u64,
    fat: Vec<u32>,
    mini_fat: Vec<u32>,
    mini_stream: Vec<u8>,
    streams: BTreeMap<String, CfbDirEntry>,
}

/// Returns `true` when `bytes` is an OLE2 container whose initial directory sector lists
/// stream `ascii_name`.
#[must_use]
pub(crate) fn ole2_first_dir_has_stream(bytes: &[u8], ascii_name: &[u8]) -> bool {
    if bytes.len() < CFB_HEADER_SIZE + DIR_ENTRY_SIZE || !bytes.starts_with(&OLE2_MAGIC) {
        return false;
    }
    let Some(header) = parse_header_layout(bytes) else {
        return false;
    };
    let Some(dir_offset) = sector_offset(header.first_dir_sector, header.sector_size) else {
        return false;
    };
    let Some(dir_sector) = bytes.get(dir_offset..dir_offset.saturating_add(header.sector_size))
    else {
        return false;
    };
    dir_sector
        .as_chunks::<DIR_ENTRY_SIZE>()
        .0
        .iter()
        .any(|raw| matches!(raw[66], ENTRY_TYPE_STREAM) && dir_entry_name_eq_ascii(raw, ascii_name))
}

/// Returns `true` when `bytes` is an OLE2 container whose initial directory sector lists `"WordDocument"`.
#[must_use]
pub fn sniff_doc_ole2_magic(bytes: &[u8]) -> bool {
    ole2_first_dir_has_stream(bytes, b"WordDocument")
}

struct CfbHeader {
    major_version: u16,
    sector_size: usize,
    mini_sector_size: usize,
    num_fat_sectors: usize,
    first_dir_sector: u32,
    mini_cutoff: u64,
    first_mini_fat_sector: u32,
    num_mini_fat_sectors: usize,
    first_difat_sector: u32,
    num_difat_sectors: usize,
}

fn parse_header_layout(bytes: &[u8]) -> Option<CfbHeader> {
    if bytes.len() < CFB_HEADER_SIZE || !bytes.starts_with(&OLE2_MAGIC) {
        return None;
    }
    if read_u16_le(bytes, 0x1C) != Some(0xFFFE) {
        return None;
    }
    let major_version = read_u16_le(bytes, 0x1A)?;
    let sector_shift = read_u16_le(bytes, 0x1E)?;
    let mini_shift = read_u16_le(bytes, 0x20)?;
    let sector_size = match (major_version, sector_shift) {
        (3, 9) => 512usize,
        (4, 12) => 4096usize,
        _ => return None,
    };
    if mini_shift != 6 {
        return None;
    }
    Some(CfbHeader {
        major_version,
        sector_size,
        mini_sector_size: 64,
        num_fat_sectors: read_u32_le(bytes, 0x2C)? as usize,
        first_dir_sector: read_u32_le(bytes, 0x30)?,
        mini_cutoff: u64::from(read_u32_le(bytes, 0x38)?),
        first_mini_fat_sector: read_u32_le(bytes, 0x3C)?,
        num_mini_fat_sectors: read_u32_le(bytes, 0x40)? as usize,
        first_difat_sector: read_u32_le(bytes, 0x44)?,
        num_difat_sectors: read_u32_le(bytes, 0x48)? as usize,
    })
}

impl<'a> CfbFile<'a> {
    /// Parses an MS-CFB byte slice under `limits` and `cancel`.
    pub(crate) fn parse(
        bytes: &'a [u8],
        limits: &ResourceLimits,
        cancel: &CancellationToken,
    ) -> Result<Self, IoError> {
        cancel.check()?;
        let cap = limits.max_package_bytes.min(MAX_DOC_BYTES);
        if bytes.len() > cap {
            return Err(IoError::LimitExceeded(format!(
                "DOC input size {} exceeds limit {cap}",
                bytes.len()
            )));
        }
        let header = parse_header_layout(bytes)
            .ok_or_else(|| IoError::Doc("invalid MS-CFB (OLE2) compound file header".to_owned()))?;
        if header.num_fat_sectors > MAX_DOC_SECTORS || header.num_difat_sectors > MAX_DOC_SECTORS {
            return Err(IoError::LimitExceeded(
                "DOC CFB FAT/DIFAT sector count exceeds limit".to_owned(),
            ));
        }

        let difat = collect_difat(bytes, &header, cancel)?;
        let fat = build_fat(bytes, &header, &difat, cancel)?;
        let dir_bytes = read_sector_chain(
            bytes,
            &fat,
            header.first_dir_sector,
            header.sector_size,
            MAX_DOC_DIR_ENTRIES * DIR_ENTRY_SIZE,
            cancel,
        )?;
        let (streams, root_entry) = parse_directory(&dir_bytes, header.major_version)?;
        let mini_fat = read_mini_fat(bytes, &fat, &header, cancel)?;
        let mini_stream = match root_entry {
            Some(root) if root.stream_size > 0 && root.start_sector != ENDOFCHAIN => {
                let mini_cap = cap.min(usize::try_from(root.stream_size).unwrap_or(cap));
                read_sector_chain(
                    bytes,
                    &fat,
                    root.start_sector,
                    header.sector_size,
                    mini_cap,
                    cancel,
                )?
            }
            _ => Vec::new(),
        };

        Ok(Self {
            data: bytes,
            sector_size: header.sector_size,
            mini_sector_size: header.mini_sector_size,
            mini_cutoff: header.mini_cutoff,
            fat,
            mini_fat,
            mini_stream,
            streams,
        })
    }

    pub(crate) fn has_stream(&self, name: &str) -> bool {
        self.streams.contains_key(&name.to_ascii_lowercase())
    }

    pub(crate) fn is_encrypted_ooxml_wrapper(&self) -> bool {
        !self.has_stream("WordDocument")
            && (self.has_stream("EncryptionInfo") || self.has_stream("EncryptedPackage"))
    }

    pub(crate) fn read_stream(
        &self,
        name: &str,
        max_bytes: usize,
        cancel: &CancellationToken,
    ) -> Result<Option<Vec<u8>>, IoError> {
        cancel.check()?;
        let Some(entry) = self.streams.get(&name.to_ascii_lowercase()) else {
            return Ok(None);
        };
        if entry.obj_type != ENTRY_TYPE_STREAM {
            return Ok(None);
        }
        let declared = usize::try_from(entry.stream_size).map_err(|_| {
            IoError::LimitExceeded(format!("DOC stream `{name}` size overflows address space"))
        })?;
        if declared > max_bytes {
            return Err(IoError::LimitExceeded(format!(
                "DOC stream `{name}` size {declared} exceeds cap {max_bytes}"
            )));
        }
        if declared == 0 || entry.start_sector == ENDOFCHAIN || entry.start_sector == FREESECT {
            return Ok(Some(Vec::new()));
        }

        let raw = if entry.stream_size < self.mini_cutoff {
            read_mini_chain(
                &self.mini_stream,
                &self.mini_fat,
                entry.start_sector,
                self.mini_sector_size,
                declared,
                cancel,
            )?
        } else {
            read_sector_chain(
                self.data,
                &self.fat,
                entry.start_sector,
                self.sector_size,
                declared,
                cancel,
            )?
        };
        let mut out = raw;
        if out.len() > declared {
            out.truncate(declared);
        }
        if out.len() < declared {
            return Err(IoError::Doc(format!(
                "DOC stream `{name}` truncated ({} < {declared} bytes)",
                out.len()
            )));
        }
        Ok(Some(out))
    }
}

fn collect_difat(
    bytes: &[u8],
    header: &CfbHeader,
    cancel: &CancellationToken,
) -> Result<Vec<u32>, IoError> {
    let mut fat_sectors = Vec::with_capacity(header.num_fat_sectors.min(DIFAT_INLINE_COUNT + 256));
    for i in 0..DIFAT_INLINE_COUNT {
        let Some(sec) = read_u32_le(bytes, 0x4C + i * 4) else {
            break;
        };
        if sec <= MAX_REGULAR_SECT {
            fat_sectors.push(sec);
        }
    }

    let entries_per_difat = header.sector_size / 4 - 1;
    let mut cur = header.first_difat_sector;
    let mut seen = BTreeSet::new();
    let mut steps = 0usize;
    while cur <= MAX_REGULAR_SECT && steps < header.num_difat_sectors {
        cancel.check()?;
        if !seen.insert(cur) || fat_sectors.len() >= header.num_fat_sectors {
            return Err(IoError::Doc(
                "cyclic or malformed CFB DIFAT chain".to_owned(),
            ));
        }
        let slice = sector_slice(bytes, cur, header.sector_size)?;
        for idx in 0..entries_per_difat {
            if fat_sectors.len() >= header.num_fat_sectors {
                break;
            }
            let sec = read_u32_le(slice, idx * 4).unwrap_or(FREESECT);
            if sec <= MAX_REGULAR_SECT {
                fat_sectors.push(sec);
            }
        }
        cur = read_u32_le(slice, entries_per_difat * 4).unwrap_or(ENDOFCHAIN);
        steps += 1;
    }

    Ok(fat_sectors)
}

fn build_fat(
    bytes: &[u8],
    header: &CfbHeader,
    difat: &[u32],
    cancel: &CancellationToken,
) -> Result<Vec<u32>, IoError> {
    let entries_per_sec = header.sector_size / 4;
    let total_entries = difat.len().saturating_mul(entries_per_sec);
    if total_entries > MAX_DOC_SECTORS {
        return Err(IoError::LimitExceeded(
            "DOC FAT sector table exceeds MAX_DOC_SECTORS".to_owned(),
        ));
    }
    let mut fat = Vec::with_capacity(total_entries);
    for &sec in difat {
        cancel.check()?;
        let slice = sector_slice(bytes, sec, header.sector_size)?;
        for chunk in slice.as_chunks::<4>().0 {
            fat.push(u32::from_le_bytes(*chunk));
        }
    }
    Ok(fat)
}

fn read_mini_fat(
    bytes: &[u8],
    fat: &[u32],
    header: &CfbHeader,
    cancel: &CancellationToken,
) -> Result<Vec<u32>, IoError> {
    if header.num_mini_fat_sectors == 0 || header.first_mini_fat_sector > MAX_REGULAR_SECT {
        return Ok(Vec::new());
    }
    let cap = header
        .num_mini_fat_sectors
        .min(MAX_DOC_SECTORS)
        .saturating_mul(header.sector_size);
    let raw = read_sector_chain(
        bytes,
        fat,
        header.first_mini_fat_sector,
        header.sector_size,
        cap,
        cancel,
    )?;
    Ok(raw
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect())
}

fn read_sector_chain(
    bytes: &[u8],
    fat: &[u32],
    start: u32,
    sector_size: usize,
    max_bytes: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, IoError> {
    let mut out = Vec::with_capacity(max_bytes.min(64 * 1024));
    let mut cur = start;
    let mut visited = BTreeSet::new();
    while cur <= MAX_REGULAR_SECT {
        cancel.check()?;
        if !visited.insert(cur) {
            return Err(IoError::Doc("cyclic CFB FAT sector chain".to_owned()));
        }
        if visited.len() > MAX_DOC_SECTORS {
            return Err(IoError::LimitExceeded(
                "DOC FAT sector chain exceeds MAX_DOC_SECTORS".to_owned(),
            ));
        }
        let slice = sector_slice_partial(bytes, cur, sector_size)?;
        let take = (max_bytes.saturating_sub(out.len())).min(slice.len());
        out.extend_from_slice(&slice[..take]);
        if out.len() >= max_bytes {
            break;
        }
        let next = *fat
            .get(cur as usize)
            .ok_or_else(|| IoError::Doc(format!("CFB sector index {cur} out of FAT bounds")))?;
        if next == FATSECT || next == DIFSECT || next == FREESECT {
            return Err(IoError::Doc("invalid CFB FAT chain sentinel".to_owned()));
        }
        cur = next;
    }
    Ok(out)
}

fn read_mini_chain(
    mini_stream: &[u8],
    mini_fat: &[u32],
    start: u32,
    mini_sector_size: usize,
    max_bytes: usize,
    cancel: &CancellationToken,
) -> Result<Vec<u8>, IoError> {
    let mut out = Vec::with_capacity(max_bytes.min(8192));
    let mut cur = start;
    let mut visited = BTreeSet::new();
    while cur <= MAX_REGULAR_SECT {
        cancel.check()?;
        if !visited.insert(cur) {
            return Err(IoError::Doc("cyclic CFB mini-FAT chain".to_owned()));
        }
        let off = (cur as usize)
            .checked_mul(mini_sector_size)
            .ok_or_else(|| IoError::Doc("CFB mini-sector offset overflow".to_owned()))?;
        let end = off
            .checked_add(mini_sector_size)
            .ok_or_else(|| IoError::Doc("CFB mini-sector end overflow".to_owned()))?;
        let slice = mini_stream
            .get(off..end)
            .ok_or_else(|| IoError::Doc("CFB mini-stream truncated".to_owned()))?;
        let take = (max_bytes.saturating_sub(out.len())).min(slice.len());
        out.extend_from_slice(&slice[..take]);
        if out.len() >= max_bytes {
            break;
        }
        cur = *mini_fat
            .get(cur as usize)
            .ok_or_else(|| IoError::Doc("CFB mini-FAT index out of bounds".to_owned()))?;
    }
    Ok(out)
}

struct ParsedDirSlot {
    entry: CfbDirEntry,
    left_id: u32,
    right_id: u32,
}

fn collect_root_children(
    slots: &[Option<ParsedDirSlot>],
    root_child: u32,
) -> BTreeMap<String, CfbDirEntry> {
    let mut streams = BTreeMap::new();
    let mut visited = BTreeSet::new();
    let mut stack = vec![root_child as usize];
    while let Some(idx) = stack.pop() {
        if idx == 0 || !visited.insert(idx) {
            continue;
        }
        let Some(Some(slot)) = slots.get(idx) else {
            continue;
        };
        if (slot.left_id as usize) < slots.len() {
            stack.push(slot.left_id as usize);
        }
        if (slot.right_id as usize) < slots.len() {
            stack.push(slot.right_id as usize);
        }
        if slot.entry.obj_type == ENTRY_TYPE_STREAM {
            streams
                .entry(slot.entry.name_lower.clone())
                .or_insert_with(|| slot.entry.clone());
        }
    }
    streams
}

fn parse_directory(
    dir_bytes: &[u8],
    major_version: u16,
) -> Result<(BTreeMap<String, CfbDirEntry>, Option<CfbDirEntry>), IoError> {
    let count = dir_bytes.len() / DIR_ENTRY_SIZE;
    if count > MAX_DOC_DIR_ENTRIES {
        return Err(IoError::LimitExceeded(
            "DOC directory entry count exceeds MAX_DOC_DIR_ENTRIES".to_owned(),
        ));
    }
    let mut slots: Vec<Option<ParsedDirSlot>> = Vec::with_capacity(count);
    let mut root_slot: Option<(CfbDirEntry, u32)> = None;
    for raw in dir_bytes.as_chunks::<DIR_ENTRY_SIZE>().0 {
        let obj_type = raw[66];
        let name_bytes_len = usize::from(u16::from_le_bytes([raw[64], raw[65]]));
        if obj_type == 0 || name_bytes_len > 64 {
            slots.push(None);
            continue;
        }
        let name = decode_dir_name(&raw[..name_bytes_len]);
        let left_id = read_u32_le(raw, 68).unwrap_or(FREESECT);
        let right_id = read_u32_le(raw, 72).unwrap_or(FREESECT);
        let child_id = read_u32_le(raw, 76).unwrap_or(FREESECT);
        let start_sector = read_u32_le(raw, 116).unwrap_or(ENDOFCHAIN);
        let stream_size = if major_version == 3 {
            u64::from(read_u32_le(raw, 120).unwrap_or(0))
        } else {
            read_u64_le(raw, 120).unwrap_or(0)
        };
        let entry = CfbDirEntry {
            name_lower: name.to_ascii_lowercase(),
            obj_type,
            start_sector,
            stream_size,
        };
        if obj_type == ENTRY_TYPE_ROOT && root_slot.is_none() {
            root_slot = Some((entry.clone(), child_id));
        }
        slots.push(Some(ParsedDirSlot {
            entry,
            left_id,
            right_id,
        }));
    }

    let mut streams = match &root_slot {
        Some((_, cid)) if *cid != 0 && (*cid as usize) < slots.len() => {
            collect_root_children(&slots, *cid)
        }
        _ => BTreeMap::new(),
    };
    if streams.is_empty() {
        for slot in slots.iter().flatten() {
            if slot.entry.obj_type == ENTRY_TYPE_STREAM {
                streams
                    .entry(slot.entry.name_lower.clone())
                    .or_insert_with(|| slot.entry.clone());
            }
        }
    }
    Ok((streams, root_slot.map(|(entry, _)| entry)))
}

fn decode_dir_name(raw: &[u8]) -> String {
    let mut units: Vec<u16> = raw
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    while units.last() == Some(&0) {
        units.pop();
    }
    String::from_utf16_lossy(&units)
}

fn dir_entry_name_eq_ascii(raw: &[u8], expected: &[u8]) -> bool {
    let name_bytes_len = usize::from(u16::from_le_bytes([raw[64], raw[65]]));
    let expected_bytes_len = expected.len() * 2 + 2;
    if name_bytes_len != expected_bytes_len || name_bytes_len > 64 {
        return false;
    }
    expected.iter().enumerate().all(|(idx, &b)| {
        let off = idx * 2;
        raw[off] == b && raw[off + 1] == 0
    })
}

fn sector_offset(sector: u32, sector_size: usize) -> Option<usize> {
    (sector as usize).checked_add(1)?.checked_mul(sector_size)
}

fn sector_slice(bytes: &[u8], sector: u32, sector_size: usize) -> Result<&[u8], IoError> {
    let off = sector_offset(sector, sector_size)
        .ok_or_else(|| IoError::Doc("CFB sector offset overflow".to_owned()))?;
    let end = off
        .checked_add(sector_size)
        .ok_or_else(|| IoError::Doc("CFB sector end overflow".to_owned()))?;
    bytes
        .get(off..end)
        .ok_or_else(|| IoError::Doc(format!("CFB sector {sector} past end of file")))
}

fn sector_slice_partial(bytes: &[u8], sector: u32, sector_size: usize) -> Result<&[u8], IoError> {
    let off = sector_offset(sector, sector_size)
        .ok_or_else(|| IoError::Doc("CFB sector offset overflow".to_owned()))?;
    let end = off
        .checked_add(sector_size)
        .ok_or_else(|| IoError::Doc("CFB sector end overflow".to_owned()))?;
    if off >= bytes.len() {
        return Err(IoError::Doc(format!(
            "CFB sector {sector} past end of file"
        )));
    }
    Ok(&bytes[off..end.min(bytes.len())])
}

pub(crate) fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let b = bytes.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

pub(crate) fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let b = bytes.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub(crate) fn read_i32_le(bytes: &[u8], off: usize) -> Option<i32> {
    let b = bytes.get(off..off.checked_add(4)?)?;
    Some(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub(crate) fn read_u64_le(bytes: &[u8], off: usize) -> Option<u64> {
    let b = bytes.get(off..off.checked_add(8)?)?;
    Some(u64::from_le_bytes([
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
    ]))
}

pub(crate) fn map_encrypted_container_err() -> IoError {
    IoError::Engine(EngineError::EncryptedDocumentUnsupported)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_raw_dir_entry(
        name: &str,
        obj_type: u8,
        left_id: u32,
        right_id: u32,
        child_id: u32,
        start_sector: u32,
        stream_size: u32,
    ) -> [u8; DIR_ENTRY_SIZE] {
        let mut raw = [0u8; DIR_ENTRY_SIZE];
        let units: Vec<u16> = name.encode_utf16().collect();
        for (i, u) in units.iter().enumerate() {
            raw[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
        }
        raw[64..66].copy_from_slice(&(((units.len() + 1) * 2) as u16).to_le_bytes());
        raw[66] = obj_type;
        raw[68..72].copy_from_slice(&left_id.to_le_bytes());
        raw[72..76].copy_from_slice(&right_id.to_le_bytes());
        raw[76..80].copy_from_slice(&child_id.to_le_bytes());
        raw[116..120].copy_from_slice(&start_sector.to_le_bytes());
        raw[120..124].copy_from_slice(&stream_size.to_le_bytes());
        raw
    }

    #[test]
    fn parse_directory_walks_root_siblings_only_and_falls_back_when_zeroed() {
        // Slot 0: Root Entry (child = 2, i.e. ObjectPool)
        // Slot 1: unused
        // Slot 2: ObjectPool storage (left = 4 WordDocument, right = 5 1Table, child = 3 embedded 1Table)
        // Slot 3: nested 1Table inside ObjectPool (small 4096 bytes; MUST NOT override slot 5)
        // Slot 4: root WordDocument (8760 bytes)
        // Slot 5: root 1Table (19697 bytes)
        let entries = [
            make_raw_dir_entry("Root Entry", ENTRY_TYPE_ROOT, FREESECT, FREESECT, 2, ENDOFCHAIN, 0),
            [0u8; DIR_ENTRY_SIZE],
            make_raw_dir_entry("ObjectPool", 1, 4, 5, 3, ENDOFCHAIN, 0),
            make_raw_dir_entry("1Table", ENTRY_TYPE_STREAM, FREESECT, FREESECT, FREESECT, 93, 4096),
            make_raw_dir_entry("WordDocument", ENTRY_TYPE_STREAM, FREESECT, FREESECT, FREESECT, 0, 8760),
            make_raw_dir_entry("1Table", ENTRY_TYPE_STREAM, FREESECT, FREESECT, FREESECT, 199, 19697),
        ];
        let dir_bytes: Vec<u8> = entries.into_iter().flatten().collect();
        let (streams, root) = parse_directory(&dir_bytes, 3).expect("parse nested dir");
        assert!(root.is_some());
        assert_eq!(streams.get("worddocument").map(|e| e.start_sector), Some(0));
        assert_eq!(streams.get("1table").map(|e| e.start_sector), Some(199));
        assert_eq!(streams.get("1table").map(|e| e.stream_size), Some(19697));

        // Zeroed sibling/child pointers (synthetic flat CFB) fall back cleanly.
        let flat = [
            make_raw_dir_entry("Root Entry", ENTRY_TYPE_ROOT, 0, 0, 0, ENDOFCHAIN, 0),
            make_raw_dir_entry("WordDocument", ENTRY_TYPE_STREAM, 0, 0, 0, 10, 512),
        ];
        let flat_bytes: Vec<u8> = flat.into_iter().flatten().collect();
        let (flat_streams, _) = parse_directory(&flat_bytes, 3).expect("parse flat dir");
        assert_eq!(flat_streams.get("worddocument").map(|e| e.start_sector), Some(10));
    }

    #[test]
    fn read_sector_chain_allows_unpadded_final_sector_and_rejects_short_or_oob() {
        let cancel = CancellationToken::new();
        let sec_sz = 512usize;
        // Header sector (512B) + sector 0 (512B) + partial sector 1 (42B) = 1066 bytes.
        let mut bytes = vec![0xABu8; 512 + 512 + 42];
        bytes[512..516].copy_from_slice(b"SEC0");
        bytes[1024..1028].copy_from_slice(b"END1");
        let fat = vec![1u32, ENDOFCHAIN];

        // Full chain fits 554 bytes (`512 + 42`): requesting 554 bytes succeeds cleanly.
        let ok = read_sector_chain(&bytes, &fat, 0, sec_sz, 554, &cancel).expect("unpadded final sector");
        assert_eq!(ok.len(), 554);
        assert_eq!(&ok[..4], b"SEC0");
        assert_eq!(&ok[512..516], b"END1");

        // If stream declares 600 bytes (> 554 available), read_sector_chain returns 554 (< 600) so caller rejects truncation.
        let short = read_sector_chain(&bytes, &fat, 0, sec_sz, 600, &cancel).expect("partial read");
        assert_eq!(short.len(), 554);

        // Sector starting completely past EOF still fails with "past end of file".
        let oob = read_sector_chain(&bytes, &fat, 2, sec_sz, 16, &cancel).unwrap_err();
        assert!(
            oob.to_string().contains("past end of file"),
            "unexpected error: {oob}"
        );
    }
}
