#![forbid(unsafe_code)]

//! Pure-`std` Win32 `.ico` -> `.res` compiler emitting `RT_ICON` `1..=N` and `RT_GROUP_ICON` `1`.

use std::fmt;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const GROUP_ICON_ID: u16 = 1;
const RES_HEADER_SIZE: u32 = 32;
const RES_ICON_FLAGS: u16 = 0x1010;
const RES_GROUP_FLAGS: u16 = 0x1030;
const MAX_ICO_ENTRIES: usize = 64;
const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// Failure returned when parsing a `.ico` payload or compiling Win32 `.res` records.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WinResError {
    message: String,
}

impl WinResError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for WinResError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for WinResError {}

struct ParsedIcoEntry<'a> {
    dir_entry: &'a [u8],
    payload: &'a [u8],
}

fn read_le_u16(bytes: &[u8], off: usize) -> Result<u16, WinResError> {
    let slice = bytes
        .get(off..off + 2)
        .ok_or_else(|| WinResError::new("truncated ICO u16 field"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_le_u32(bytes: &[u8], off: usize) -> Result<u32, WinResError> {
    let slice = bytes
        .get(off..off + 4)
        .ok_or_else(|| WinResError::new("truncated ICO u32 field"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_be_u32(bytes: &[u8], off: usize) -> Result<u32, WinResError> {
    let slice = bytes
        .get(off..off + 4)
        .ok_or_else(|| WinResError::new("truncated PNG u32 field"))?;
    Ok(u32::from_be_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn validate_png_entry(entry: &[u8], payload: &[u8]) -> Result<(), WinResError> {
    if payload.len() < 24 || !payload.starts_with(&PNG_MAGIC) || &payload[12..16] != b"IHDR" {
        return Err(WinResError::new(
            "ICO entry payload is not a valid PNG with IHDR header",
        ));
    }
    let width = read_be_u32(payload, 16)?;
    let height = read_be_u32(payload, 20)?;
    let expected_w = if entry[0] == 0 {
        256
    } else {
        u32::from(entry[0])
    };
    let expected_h = if entry[1] == 0 {
        256
    } else {
        u32::from(entry[1])
    };
    if width != expected_w || height != expected_h {
        return Err(WinResError::new(format!(
            "ICO entry dimensions {expected_w}x{expected_h} do not match PNG IHDR {width}x{height}"
        )));
    }
    Ok(())
}

fn parse_ico_entries(ico_bytes: &[u8]) -> Result<Vec<ParsedIcoEntry<'_>>, WinResError> {
    if ico_bytes.len() < 6 {
        return Err(WinResError::new("ICO input shorter than 6-byte ICONDIR"));
    }
    if read_le_u16(ico_bytes, 0)? != 0 || read_le_u16(ico_bytes, 2)? != 1 {
        return Err(WinResError::new("invalid ICO header reserved/type fields"));
    }
    let count = usize::from(read_le_u16(ico_bytes, 4)?);
    if count == 0 || count > MAX_ICO_ENTRIES {
        return Err(WinResError::new(format!(
            "ICO entry count {count} out of range 1..={MAX_ICO_ENTRIES}"
        )));
    }
    let table_len = count
        .checked_mul(16)
        .and_then(|n| n.checked_add(6))
        .ok_or_else(|| WinResError::new("ICO directory table size overflow"))?;
    if table_len > ico_bytes.len() {
        return Err(WinResError::new("truncated ICO ICONDIRENTRY table"));
    }

    let mut entries = Vec::with_capacity(count);
    for idx in 0..count {
        let dir_off = 6 + idx * 16;
        let dir_entry = &ico_bytes[dir_off..dir_off + 16];
        let payload_len = usize::try_from(read_le_u32(dir_entry, 8)?)
            .map_err(|_| WinResError::new("ICO entry size overflows usize"))?;
        let payload_off = usize::try_from(read_le_u32(dir_entry, 12)?)
            .map_err(|_| WinResError::new("ICO entry offset overflows usize"))?;
        if payload_off < table_len {
            return Err(WinResError::new("ICO payload overlaps ICONDIR table"));
        }
        let payload_end = payload_off
            .checked_add(payload_len)
            .ok_or_else(|| WinResError::new("ICO payload offset overflow"))?;
        let payload = ico_bytes
            .get(payload_off..payload_end)
            .ok_or_else(|| WinResError::new("ICO payload extends past EOF"))?;
        validate_png_entry(dir_entry, payload)?;
        entries.push(ParsedIcoEntry { dir_entry, payload });
    }
    Ok(entries)
}

fn push_res_record(
    out: &mut Vec<u8>,
    type_id: u16,
    name_id: u16,
    memory_flags: u16,
    data: &[u8],
) -> Result<(), WinResError> {
    let data_size =
        u32::try_from(data.len()).map_err(|_| WinResError::new("resource payload exceeds u32"))?;
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&RES_HEADER_SIZE.to_le_bytes());
    out.extend_from_slice(&u16::MAX.to_le_bytes());
    out.extend_from_slice(&type_id.to_le_bytes());
    out.extend_from_slice(&u16::MAX.to_le_bytes());
    out.extend_from_slice(&name_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&memory_flags.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    Ok(())
}

/// Compiles PNG-in-ICO bytes into a Win32 `.res` resource stream with `RT_GROUP_ICON` ID `1`.
pub fn compile_ico_to_res(ico_bytes: &[u8]) -> Result<Vec<u8>, WinResError> {
    let entries = parse_ico_entries(ico_bytes)?;
    let count_u16 = u16::try_from(entries.len())
        .map_err(|_| WinResError::new("ICO entry count exceeds u16"))?;

    let mut out = Vec::new();
    // Standard 32-byte empty resource header identifying a 32-bit Win32 .res stream.
    push_res_record(&mut out, 0, 0, 0, &[])?;

    let mut group_data = Vec::with_capacity(6 + entries.len() * 14);
    group_data.extend_from_slice(&0u16.to_le_bytes());
    group_data.extend_from_slice(&1u16.to_le_bytes());
    group_data.extend_from_slice(&count_u16.to_le_bytes());

    for (idx, entry) in entries.iter().enumerate() {
        let icon_id =
            u16::try_from(idx + 1).map_err(|_| WinResError::new("ICO ordinal ID exceeds u16"))?;
        push_res_record(&mut out, RT_ICON, icon_id, RES_ICON_FLAGS, entry.payload)?;
        group_data.extend_from_slice(&entry.dir_entry[..12]);
        group_data.extend_from_slice(&icon_id.to_le_bytes());
    }

    push_res_record(
        &mut out,
        RT_GROUP_ICON,
        GROUP_ICON_ID,
        RES_GROUP_FLAGS,
        &group_data,
    )?;
    Ok(out)
}

// Both application build scripts also load this module by path.
#[cfg(test)]
#[path = "win_res/tests.rs"]
mod tests;
