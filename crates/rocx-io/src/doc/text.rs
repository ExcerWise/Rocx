//! Piece-table (`Clx`/`PlcPcd`) and WW6 fallback text extraction for binary `.doc`.

use encoding_rs::WINDOWS_1252;

use crate::IoError;
use crate::doc::cfb::{read_u16_le, read_u32_le};
use crate::doc::fib::WordFib;
use crate::limits::MAX_DOC_PIECES;

const FC_COMPRESSED_BIT: u32 = 0x4000_0000;
const FC_MASK: u32 = 0x3FFF_FFFF;

/// One contiguous character-position (CP) piece backed by `WordDocument` bytes.
#[derive(Debug, Clone, Copy)]
pub(crate) struct TextPiece {
    pub(crate) cp_start: u32,
    pub(crate) cp_end: u32,
    pub(crate) fc_start: u32,
    pub(crate) compressed: bool,
}

impl TextPiece {
    /// Maps a CP inside `[cp_start, cp_end)` to its byte offset (FC) in `WordDocument`.
    pub(crate) fn fc_for_cp(&self, cp: u32) -> u32 {
        let delta = cp.saturating_sub(self.cp_start);
        if self.compressed {
            self.fc_start.saturating_add(delta)
        } else {
            self.fc_start.saturating_add(delta.saturating_mul(2))
        }
    }
}

/// Decoded full character stream (`0..total_cps`) plus piece table for CP->FC lookups.
#[derive(Debug, Clone)]
pub(crate) struct DocTextStream {
    pub(crate) units: Vec<u16>,
    pub(crate) pieces: Vec<TextPiece>,
}

impl DocTextStream {
    pub(crate) fn extract(word_doc: &[u8], table: &[u8], fib: &WordFib) -> Result<Self, IoError> {
        if !fib.is_ww8 || fib.clx.lcb == 0 {
            return extract_ww6(word_doc, fib);
        }
        let clx = fib.slice_table(table, fib.clx).ok_or_else(|| {
            IoError::Doc("WW8 Clx piece table out of table stream bounds".to_owned())
        })?;
        let pcdt = locate_pcdt(clx)?;
        let pieces = parse_plcpcd(pcdt)?;
        let total_cp = fib
            .ccp_text
            .saturating_add(fib.ccp_ftn)
            .saturating_add(fib.ccp_hdd)
            .saturating_add(fib.ccp_atn)
            .saturating_add(fib.ccp_edn);
        let units = decode_pieces_units(word_doc, &pieces, total_cp)?;
        Ok(Self { units, pieces })
    }

    /// Maps character position `cp` to byte offset (`FC`) in `WordDocument`.
    pub(crate) fn fc_at_cp(&self, cp: u32) -> Option<u32> {
        let idx = self
            .pieces
            .binary_search_by(|p| {
                if cp < p.cp_start {
                    std::cmp::Ordering::Greater
                } else if cp >= p.cp_end {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .ok()?;
        Some(self.pieces[idx].fc_for_cp(cp))
    }
}

fn locate_pcdt(clx: &[u8]) -> Result<&[u8], IoError> {
    let mut pos = 0usize;
    let mut steps = 0usize;
    while pos < clx.len() && steps < MAX_DOC_PIECES {
        steps += 1;
        match clx[pos] {
            0x01 => {
                let cb = usize::from(
                    read_u16_le(clx, pos + 1)
                        .ok_or_else(|| IoError::Doc("truncated Prc in WW8 Clx".to_owned()))?,
                );
                pos = pos
                    .checked_add(3 + cb)
                    .filter(|&end| end <= clx.len())
                    .ok_or_else(|| IoError::Doc("invalid Prc length in WW8 Clx".to_owned()))?;
            }
            0x02 => {
                let lcb =
                    usize::try_from(read_u32_le(clx, pos + 1).ok_or_else(|| {
                        IoError::Doc("truncated Pcdt header in WW8 Clx".to_owned())
                    })?)
                    .map_err(|_| IoError::LimitExceeded("Pcdt length overflow".to_owned()))?;
                let start = pos + 5;
                let end = start
                    .checked_add(lcb)
                    .filter(|&e| e <= clx.len())
                    .ok_or_else(|| IoError::Doc("Pcdt extends past Clx".to_owned()))?;
                return Ok(&clx[start..end]);
            }
            other => {
                return Err(IoError::Doc(format!(
                    "unexpected Clxt tag 0x{other:02X} in WW8 Clx"
                )));
            }
        }
    }
    Err(IoError::Doc("missing Pcdt (0x02) in WW8 Clx".to_owned()))
}

fn parse_plcpcd(pcdt: &[u8]) -> Result<Vec<TextPiece>, IoError> {
    if pcdt.len() < 4 || !(pcdt.len() - 4).is_multiple_of(12) {
        return Err(IoError::Doc("malformed PlcPcd size".to_owned()));
    }
    let count = (pcdt.len() - 4) / 12;
    if count > MAX_DOC_PIECES {
        return Err(IoError::LimitExceeded(format!(
            "DOC piece count {count} exceeds MAX_DOC_PIECES ({MAX_DOC_PIECES})"
        )));
    }
    let pcd_base = (count + 1) * 4;
    let mut pieces = Vec::with_capacity(count);
    for i in 0..count {
        let cp_start = read_u32_le(pcdt, i * 4).unwrap_or(0);
        let cp_end = read_u32_le(pcdt, (i + 1) * 4).unwrap_or(0);
        if cp_end < cp_start {
            return Err(IoError::Doc("non-monotonic CP range in PlcPcd".to_owned()));
        }
        let raw_fc = read_u32_le(pcdt, pcd_base + i * 8 + 2).unwrap_or(0);
        let compressed = (raw_fc & FC_COMPRESSED_BIT) != 0;
        let masked = raw_fc & FC_MASK;
        let fc_start = if compressed { masked / 2 } else { masked };
        pieces.push(TextPiece {
            cp_start,
            cp_end,
            fc_start,
            compressed,
        });
    }
    Ok(pieces)
}

fn decode_pieces_units(
    word_doc: &[u8],
    pieces: &[TextPiece],
    expected_cps: u32,
) -> Result<Vec<u16>, IoError> {
    let max_cp = pieces
        .last()
        .map_or(0, |p| p.cp_end)
        .min(expected_cps.max(pieces.last().map_or(0, |p| p.cp_end)));
    let cap = usize::try_from(max_cp).unwrap_or(0).min(16 * 1024 * 1024);
    let mut units = Vec::with_capacity(cap);

    for piece in pieces {
        let cp_len = usize::try_from(piece.cp_end.saturating_sub(piece.cp_start)).unwrap_or(0);
        let start = usize::try_from(piece.fc_start).unwrap_or(usize::MAX);
        if piece.compressed {
            let end = start.saturating_add(cp_len);
            let slice = word_doc.get(start..end).ok_or_else(|| {
                IoError::Doc("compressed text piece extends past WordDocument".to_owned())
            })?;
            let (decoded, _, _) = WINDOWS_1252.decode(slice);
            for ch in decoded.chars() {
                let mut buf = [0u16; 2];
                units.extend_from_slice(ch.encode_utf16(&mut buf));
            }
        } else {
            let byte_len = cp_len.saturating_mul(2);
            let end = start.saturating_add(byte_len);
            let slice = word_doc.get(start..end).ok_or_else(|| {
                IoError::Doc("UTF-16LE text piece extends past WordDocument".to_owned())
            })?;
            for pair in slice.as_chunks::<2>().0 {
                units.push(u16::from_le_bytes(*pair));
            }
        }
    }
    Ok(units)
}

fn extract_ww6(word_doc: &[u8], fib: &WordFib) -> Result<DocTextStream, IoError> {
    let start = usize::try_from(fib.ww6_fc_min).unwrap_or(0);
    let end = usize::try_from(fib.ww6_fc_mac).unwrap_or(start);
    let slice = word_doc.get(start..end).ok_or_else(|| {
        IoError::Doc("WW6 fcMin..fcMac range out of WordDocument bounds".to_owned())
    })?;
    let (decoded, _, _) = WINDOWS_1252.decode(slice);
    let units: Vec<u16> = decoded.encode_utf16().collect();
    let cp_end = u32::try_from(units.len()).unwrap_or(u32::MAX);
    let pieces = vec![TextPiece {
        cp_start: 0,
        cp_end,
        fc_start: fib.ww6_fc_min,
        compressed: true,
    }];
    Ok(DocTextStream { units, pieces })
}

/// Decodes a UTF-16 code-unit slice (replacing unpaired surrogates cleanly).
pub(crate) fn decode_utf16_slice(units: &[u16]) -> String {
    String::from_utf16_lossy(units)
}

/// Reads a `PLCF` array of `(n+1)` `u32` CPs followed by `n` fixed `item_size`-byte structs.
pub(crate) fn parse_plcf(bytes: &[u8], item_size: usize) -> Option<(Vec<u32>, &[u8])> {
    if bytes.len() < 4 || item_size == 0 {
        return None;
    }
    let stride = 4 + item_size;
    if !(bytes.len() - 4).is_multiple_of(stride) {
        return None;
    }
    let count = (bytes.len() - 4) / stride;
    let mut cps = Vec::with_capacity(count + 1);
    for i in 0..=count {
        cps.push(read_u32_le(bytes, i * 4)?);
    }
    let payload = &bytes[(count + 1) * 4..];
    Some((cps, payload))
}
