//! Word File Information Block (FIB) parser for WW8 (Word 97-2003) and WW6 (Word 6.0/95).

use rocx_contracts::EngineError;

use crate::IoError;
use crate::doc::cfb::{read_u16_le, read_u32_le};

const WORD_WIDENT_WW8: u16 = 0xA5EC;
const WORD_WIDENT_WW6: u16 = 0xA5DC;

const FLAG_F_COMPLEX: u16 = 0x0004;
const FLAG_F_ENCRYPTED: u16 = 0x0100;
const FLAG_F_WHICH_TBL_STM: u16 = 0x0200;
const FLAG_F_OBFUSCATED: u16 = 0x8000;

/// Offset/length pair inside the table stream (`0Table` or `1Table`).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct FcLcb {
    pub(crate) fc: u32,
    pub(crate) lcb: u32,
}

/// Decoded Word File Information Block metadata and table pointers.
#[derive(Debug, Clone)]
pub(crate) struct WordFib {
    pub(crate) is_ww8: bool,
    pub(crate) n_fib: u16,
    pub(crate) table_stream_name: &'static str,
    pub(crate) f_complex: bool,
    pub(crate) ww6_fc_min: u32,
    pub(crate) ww6_fc_mac: u32,
    pub(crate) ccp_text: u32,
    pub(crate) ccp_ftn: u32,
    pub(crate) ccp_hdd: u32,
    pub(crate) ccp_atn: u32,
    pub(crate) ccp_edn: u32,
    pub(crate) stsh: FcLcb,
    pub(crate) plcffnd_ref: FcLcb,
    pub(crate) plcffnd_txt: FcLcb,
    pub(crate) plcfand_ref: FcLcb,
    pub(crate) plcfand_txt: FcLcb,
    pub(crate) plcfsed: FcLcb,
    pub(crate) plcfhdd: FcLcb,
    pub(crate) plcfbte_chpx: FcLcb,
    pub(crate) plcfbte_papx: FcLcb,
    pub(crate) sttbf_ffn: FcLcb,
    pub(crate) dop: FcLcb,
    pub(crate) clx: FcLcb,
    pub(crate) plcfend_ref: FcLcb,
    pub(crate) plcfend_txt: FcLcb,
    pub(crate) plf_lst: FcLcb,
    pub(crate) plf_lfo: FcLcb,
}

impl WordFib {
    pub(crate) fn parse(word_doc: &[u8]) -> Result<Self, IoError> {
        if word_doc.len() < 0x44 {
            return Err(IoError::Doc(
                "WordDocument stream shorter than FIB header".to_owned(),
            ));
        }
        let w_ident = read_u16_le(word_doc, 0).unwrap_or(0);
        if w_ident != WORD_WIDENT_WW8 && w_ident != WORD_WIDENT_WW6 {
            return Err(IoError::UnsupportedFormat(format!(
                "unrecognized Word FIB signature 0x{w_ident:04X}"
            )));
        }
        let n_fib = read_u16_le(word_doc, 2).unwrap_or(0);
        let flags = read_u16_le(word_doc, 0x0A).unwrap_or(0);
        if (flags & FLAG_F_ENCRYPTED) != 0 || (flags & FLAG_F_OBFUSCATED) != 0 {
            return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
        }

        let is_ww8 = w_ident == WORD_WIDENT_WW8 && n_fib >= 0x00C0;
        let table_stream_name = if (flags & FLAG_F_WHICH_TBL_STM) != 0 {
            "1Table"
        } else {
            "0Table"
        };
        let f_complex = (flags & FLAG_F_COMPLEX) != 0;

        if !is_ww8 {
            let ww6_fc_min = read_u32_le(word_doc, 0x18).unwrap_or(0);
            let ww6_fc_mac = read_u32_le(word_doc, 0x1C).unwrap_or(0);
            let raw_ccp = read_u32_le(word_doc, 0x34).unwrap_or(0);
            let ccp_text = if raw_ccp == 0 && ww6_fc_mac > ww6_fc_min {
                ww6_fc_mac.saturating_sub(ww6_fc_min)
            } else {
                raw_ccp
            };
            return Ok(Self {
                is_ww8: false,
                n_fib,
                table_stream_name,
                f_complex,
                ww6_fc_min,
                ww6_fc_mac,
                ccp_text,
                ccp_ftn: 0,
                ccp_hdd: 0,
                ccp_atn: 0,
                ccp_edn: 0,
                stsh: FcLcb::default(),
                plcffnd_ref: FcLcb::default(),
                plcffnd_txt: FcLcb::default(),
                plcfand_ref: FcLcb::default(),
                plcfand_txt: FcLcb::default(),
                plcfsed: FcLcb::default(),
                plcfhdd: FcLcb::default(),
                plcfbte_chpx: FcLcb::default(),
                plcfbte_papx: FcLcb::default(),
                sttbf_ffn: FcLcb::default(),
                dop: FcLcb::default(),
                clx: FcLcb::default(),
                plcfend_ref: FcLcb::default(),
                plcfend_txt: FcLcb::default(),
                plf_lst: FcLcb::default(),
                plf_lfo: FcLcb::default(),
            });
        }

        // FibRgW97 starts at 0x20 (csw = 14 u16 -> 28 bytes); FibRgLw97 starts at 0x40 (cslw = 22 u32 -> 88 bytes).
        let csw = usize::from(read_u16_le(word_doc, 0x20).unwrap_or(0));
        let rg_lw_off = 0x22 + csw * 2;
        let cslw = usize::from(read_u16_le(word_doc, rg_lw_off).unwrap_or(0));
        let lw_base = rg_lw_off + 2;
        let rg_fc_off = lw_base + cslw * 4;
        let cb_rg_fc = usize::from(read_u16_le(word_doc, rg_fc_off).unwrap_or(0));
        let fc_base = rg_fc_off + 2;

        if fc_base > word_doc.len() {
            return Err(IoError::Doc(
                "truncated WW8 FIB variable sections".to_owned(),
            ));
        }

        let lw = |idx: usize| -> u32 {
            if idx < cslw {
                read_u32_le(word_doc, lw_base + idx * 4).unwrap_or(0)
            } else {
                0
            }
        };
        let fc_lcb = |idx: usize| -> FcLcb {
            if idx < cb_rg_fc {
                let off = fc_base + idx * 8;
                FcLcb {
                    fc: read_u32_le(word_doc, off).unwrap_or(0),
                    lcb: read_u32_le(word_doc, off + 4).unwrap_or(0),
                }
            } else {
                FcLcb::default()
            }
        };

        Ok(Self {
            is_ww8: true,
            n_fib,
            table_stream_name,
            f_complex,
            ww6_fc_min: read_u32_le(word_doc, 0x18).unwrap_or(0),
            ww6_fc_mac: read_u32_le(word_doc, 0x1C).unwrap_or(0),
            ccp_text: lw(3),
            ccp_ftn: lw(4),
            ccp_hdd: lw(5),
            ccp_atn: lw(7),
            ccp_edn: lw(8),
            stsh: fc_lcb(1),
            plcffnd_ref: fc_lcb(2),
            plcffnd_txt: fc_lcb(3),
            plcfand_ref: fc_lcb(4),
            plcfand_txt: fc_lcb(5),
            plcfsed: fc_lcb(6),
            plcfhdd: fc_lcb(11),
            plcfbte_chpx: fc_lcb(12),
            plcfbte_papx: fc_lcb(13),
            sttbf_ffn: fc_lcb(15),
            dop: fc_lcb(31),
            clx: fc_lcb(33),
            plcfend_ref: fc_lcb(46),
            plcfend_txt: fc_lcb(47),
            plf_lst: fc_lcb(73),
            plf_lfo: fc_lcb(74),
        })
    }

    /// Reads table slice bounded within `table`.
    pub(crate) fn slice_table<'a>(&self, table: &'a [u8], span: FcLcb) -> Option<&'a [u8]> {
        let _ = self.n_fib;
        if span.lcb == 0 {
            return None;
        }
        let start = usize::try_from(span.fc).ok()?;
        let len = usize::try_from(span.lcb).ok()?;
        let end = start.checked_add(len)?;
        table.get(start..end)
    }

    /// Reads table slice from `span.fc` through `table.len()`, verifying the header span fits.
    pub(crate) fn slice_table_from_header<'a>(
        &self,
        table: &'a [u8],
        span: FcLcb,
    ) -> Option<&'a [u8]> {
        let _ = self.n_fib;
        if span.lcb < 2 {
            return None;
        }
        let start = usize::try_from(span.fc).ok()?;
        let len = usize::try_from(span.lcb).ok()?;
        let header_end = start.checked_add(len)?;
        if header_end > table.len() {
            return None;
        }
        table.get(start..)
    }
}
