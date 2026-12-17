//! WW8 SPRM, FKP (`PlcfBtePapx`/`PlcfBteChpx`), stylesheet (`STSH`), font, list, and section decoder.

use std::collections::BTreeMap;

use crate::IoError;
use crate::doc::cfb::{read_i32_le, read_u16_le, read_u32_le};
use crate::doc::fib::WordFib;
use crate::doc::text::{decode_utf16_slice, parse_plcf};
use crate::limits::{MAX_DOC_STYLES, MAX_DOC_TABLE_COLS};

const FKP_PAGE_SIZE: usize = 512;

const LEGACY_ICO_RGB: [&str; 17] = [
    "000000", "000000", "0000FF", "00FFFF", "00FF00", "FF00FF", "FF0000", "FFFF00", "FFFFFF",
    "000080", "008080", "008000", "800080", "800000", "808000", "808080", "C0C0C0",
];

const HIGHLIGHT_ICO_NAME: [&str; 17] = [
    "none",
    "black",
    "blue",
    "cyan",
    "green",
    "magenta",
    "red",
    "yellow",
    "white",
    "darkBlue",
    "darkCyan",
    "darkGreen",
    "darkMagenta",
    "darkRed",
    "darkYellow",
    "darkGray",
    "lightGray",
];

/// Character formatting properties decoded from WW8 `CHPX` / `STSH`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DocCharProps {
    pub(crate) bold: Option<bool>,
    pub(crate) bold_cs: Option<bool>,
    pub(crate) italic: Option<bool>,
    pub(crate) italic_cs: Option<bool>,
    pub(crate) strike: Option<bool>,
    pub(crate) dstrike: Option<bool>,
    pub(crate) underline: Option<u8>,
    pub(crate) size_hp: Option<u16>,
    pub(crate) size_cs_hp: Option<u16>,
    pub(crate) rtl: Option<bool>,
    pub(crate) vert_align: Option<u8>,
    pub(crate) color_hex: Option<String>,
    pub(crate) highlight: Option<&'static str>,
    pub(crate) ftc_ascii: Option<u16>,
    pub(crate) ftc_east_asia: Option<u16>,
    pub(crate) ftc_h_ansi: Option<u16>,
    pub(crate) ftc_cs: Option<u16>,
    pub(crate) small_caps: Option<bool>,
    pub(crate) all_caps: Option<bool>,
    pub(crate) vanish: Option<bool>,
    pub(crate) is_special: bool,
    pub(crate) pic_offset: Option<u32>,
}

/// Explicit custom tab stop decoded from WW8 `sprmPChgTabs` / `sprmPChgTabsPapx`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DocTabStop {
    pub(crate) pos_twips: i16,
    pub(crate) jc: u8,
    pub(crate) leader: u8,
}

/// Cell padding margins in twips decoded from WW8 `CSSA` / `dxaGapHalf`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DocCellMargins {
    pub(crate) top: Option<u16>,
    pub(crate) left: Option<u16>,
    pub(crate) bottom: Option<u16>,
    pub(crate) right: Option<u16>,
}

impl DocCellMargins {
    pub(crate) const fn is_empty(self) -> bool {
        self.top.is_none()
            && self.left.is_none()
            && self.bottom.is_none()
            && self.right.is_none()
    }
}

/// Cell vertical-merge, vertical-alignment, and padding flags decoded from WW8 `TC80` / `CSSA`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DocTableCellProps {
    /// `Some(true)` = `vMerge` restart, `Some(false)` = `vMerge` continue.
    pub(crate) vmerge: Option<bool>,
    /// `Some(1)` = center, `Some(2)` = bottom (`None` = top default).
    pub(crate) valign: Option<u8>,
    pub(crate) margins: DocCellMargins,
}

/// Floating-table positioning and wrapping distances decoded from WW8 `TAP`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DocTableFloatProps {
    pub(crate) pc: Option<u8>,
    pub(crate) dxa_abs: Option<i16>,
    pub(crate) dya_abs: Option<i16>,
    pub(crate) left_from_text: Option<i16>,
    pub(crate) top_from_text: Option<i16>,
    pub(crate) right_from_text: Option<i16>,
    pub(crate) bottom_from_text: Option<i16>,
}

impl DocTableFloatProps {
    pub(crate) const fn is_floating(self) -> bool {
        self.pc.is_some() || self.dxa_abs.is_some() || self.dya_abs.is_some()
    }
}

/// Positioned paragraph frame properties decoded from WW8 `PAPX` (`<w:framePr>`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DocFrameProps {
    pub(crate) width_twips: Option<i16>,    // 0x841A sprmPDxaWidth
    pub(crate) height_abs_raw: Option<u16>, // 0x442B sprmPWHeightAbs
    pub(crate) h_space_twips: Option<i16>,  // 0x842F sprmPDxaFromText
    pub(crate) v_space_twips: Option<i16>,  // 0x842E sprmPDyaFromText
    pub(crate) wrap: Option<u8>,            // 0x2423 sprmPWr
    pub(crate) pc: Option<u8>,              // 0x261B sprmPPc
    pub(crate) dxa_abs: Option<i16>,        // 0x8418 sprmPDxaAbs
    pub(crate) dya_abs: Option<i16>,        // 0x8419 sprmPDyaAbs
    pub(crate) lock_anchor: Option<bool>,   // 0x2430 sprmPFLockAnchor
}

impl DocFrameProps {
    pub(crate) fn is_active(self) -> bool {
        self.width_twips.is_some_and(|w| w > 0)
            || self.height_abs_raw.is_some_and(|h| (h & 0x7FFF) > 0)
            || self.dxa_abs.is_some()
            || self.dya_abs.is_some()
            || self.pc.is_some()
    }
}

/// Paragraph & table-row formatting properties decoded from WW8 `PAPX` / `STSH`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct DocParaProps {
    pub(crate) istd: u16,
    pub(crate) jc: Option<u8>,
    pub(crate) jc_is_logical: bool,
    pub(crate) bidi: Option<bool>,
    pub(crate) left_indent_twips: Option<i32>,
    pub(crate) right_indent_twips: Option<i32>,
    pub(crate) first_indent_twips: Option<i32>,
    pub(crate) space_before_twips: Option<u16>,
    pub(crate) space_after_twips: Option<u16>,
    pub(crate) line_spacing_raw: Option<(i16, u16)>,
    pub(crate) in_table: bool,
    pub(crate) is_ttp: bool,
    pub(crate) is_inner_table_cell: bool,
    pub(crate) is_inner_ttp: bool,
    pub(crate) itap: u32,
    pub(crate) ilvl: Option<u8>,
    pub(crate) ilfo: Option<u16>,
    pub(crate) page_break_before: Option<bool>,
    pub(crate) keep_next: Option<bool>,
    pub(crate) keep_lines: Option<bool>,
    pub(crate) outline_lvl: Option<u8>,
    pub(crate) table_col_widths_twips: Vec<i32>,
    pub(crate) table_col_edges_twips: Vec<i32>,
    pub(crate) table_row_height_twips: Option<i16>,
    pub(crate) table_cant_split: bool,
    pub(crate) table_header: bool,
    pub(crate) table_autofit: bool,
    pub(crate) table_bidi: bool,
    pub(crate) table_dxa_gap_half: Option<i16>,
    pub(crate) table_cell_margins: DocCellMargins,
    pub(crate) table_jc: Option<u8>,
    pub(crate) table_float: DocTableFloatProps,
    pub(crate) frame: DocFrameProps,
    pub(crate) table_cell_props: Vec<DocTableCellProps>,
    pub(crate) tab_stops: Vec<DocTabStop>,
}

/// Decoded named or built-in style entry from `STSH`.
#[derive(Debug, Clone, Default)]
pub(crate) struct DocStyleEntry {
    pub(crate) istd: u16,
    pub(crate) sti: u16,
    pub(crate) based_on: Option<u16>,
    pub(crate) is_para: bool,
    pub(crate) name: String,
    pub(crate) pap: DocParaProps,
    pub(crate) chp: DocCharProps,
}

/// Decoded list level definition for `word/numbering.xml`.
#[derive(Debug, Clone, Default)]
pub(crate) struct DocListLevel {
    pub(crate) nfc: u8,
    pub(crate) start_at: i32,
    pub(crate) jc: u8,
    pub(crate) ixch_follow: u8,
    pub(crate) text: String,
    pub(crate) pap: DocParaProps,
}

/// Decoded abstract list (`LSTF` + `LVL`) and override (`LFO`).
#[derive(Debug, Clone)]
pub(crate) struct DocListTables {
    pub(crate) lists: BTreeMap<u32, Vec<DocListLevel>>,
    pub(crate) lfo_to_lsid: Vec<u32>,
}

/// Decoded primary section geometry (`Sepx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DocSectionProps {
    pub(crate) width_twips: u16,
    pub(crate) height_twips: u16,
    pub(crate) landscape: bool,
    pub(crate) bkc: u8,
    pub(crate) mar_top: i16,
    pub(crate) mar_bottom: i16,
    pub(crate) mar_left: u16,
    pub(crate) mar_right: u16,
    pub(crate) mar_header: u16,
    pub(crate) mar_footer: u16,
    pub(crate) col_count: u16,
    pub(crate) col_space: u16,
    pub(crate) col_sep: bool,
    pub(crate) bidi: bool,
}

impl Default for DocSectionProps {
    fn default() -> Self {
        Self {
            width_twips: 12_240,
            height_twips: 15_840,
            landscape: false,
            bkc: 2,
            mar_top: 1_440,
            mar_bottom: 1_440,
            mar_left: 1_440,
            mar_right: 1_440,
            mar_header: 720,
            mar_footer: 720,
            col_count: 1,
            col_space: 720,
            col_sep: false,
            bidi: false,
        }
    }
}

/// Decoded section break boundary (`end_cp`) and geometry (`props`) from `PlcfSed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DocSectionRange {
    pub(crate) end_cp: u32,
    pub(crate) props: DocSectionProps,
}

#[derive(Debug, Clone)]
pub(crate) struct FcRun<T> {
    pub(crate) fc_start: u32,
    pub(crate) fc_end: u32,
    pub(crate) props: T,
}

/// Document-wide default font table indices decoded from WW8 `STSHI.rgftcStandardChpStsh`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DocDefaultFonts {
    pub(crate) ftc_ascii: Option<u16>,
    pub(crate) ftc_east_asia: Option<u16>,
    pub(crate) ftc_h_ansi: Option<u16>,
    pub(crate) ftc_cs: Option<u16>,
}

/// Document-level layout & compatibility flags decoded from WW8 `DOP`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct DocDocumentProps {
    pub(crate) mirror_margins: bool,
    pub(crate) default_tab_stop_twips: Option<u16>,
    pub(crate) no_tab_hang_ind: bool,
    pub(crate) space_for_ul: bool,
    pub(crate) balance_sbcs_dbcs: bool,
    pub(crate) do_not_leave_backslash_alone: bool,
    pub(crate) ul_trail_space: bool,
    pub(crate) do_not_expand_shift_return: bool,
}

/// Parsed WW8 formatting tables ready for O(log N) FC lookup.
pub(crate) struct DocFormattingCatalog {
    pub(crate) fonts: Vec<String>,
    pub(crate) default_fonts: DocDefaultFonts,
    pub(crate) dop: DocDocumentProps,
    pub(crate) styles: BTreeMap<u16, DocStyleEntry>,
    pub(crate) papx_runs: Vec<FcRun<DocParaProps>>,
    pub(crate) chpx_runs: Vec<FcRun<DocCharProps>>,
    pub(crate) lists: DocListTables,
    pub(crate) section: DocSectionProps,
    pub(crate) sections: Vec<DocSectionRange>,
}

impl DocFormattingCatalog {
    pub(crate) fn parse(
        word_doc: &[u8],
        table: &[u8],
        data_stream: &[u8],
        fib: &WordFib,
    ) -> Result<Self, IoError> {
        if !fib.is_ww8 {
            return Ok(Self {
                fonts: Vec::new(),
                default_fonts: DocDefaultFonts::default(),
                dop: DocDocumentProps::default(),
                styles: BTreeMap::new(),
                papx_runs: Vec::new(),
                chpx_runs: Vec::new(),
                lists: DocListTables {
                    lists: BTreeMap::new(),
                    lfo_to_lsid: Vec::new(),
                },
                section: DocSectionProps::default(),
                sections: Vec::new(),
            });
        }
        let fonts = fib
            .slice_table(table, fib.sttbf_ffn)
            .map(parse_font_table)
            .unwrap_or_default();
        let (styles, default_fonts) = fib
            .slice_table(table, fib.stsh)
            .map(parse_stsh)
            .transpose()?
            .unwrap_or_default();
        let dop = fib
            .slice_table(table, fib.dop)
            .map(parse_dop)
            .unwrap_or_default();
        let papx_runs = fib
            .slice_table(table, fib.plcfbte_papx)
            .map(|b| parse_papx_fkps(word_doc, b, data_stream))
            .unwrap_or_default();
        let chpx_runs = fib
            .slice_table(table, fib.plcfbte_chpx)
            .map(|b| parse_chpx_fkps(word_doc, b))
            .unwrap_or_default();
        let lists = parse_list_tables(
            fib.slice_table_from_header(table, fib.plf_lst),
            fib.slice_table(table, fib.plf_lfo),
            data_stream,
        );
        let sections = fib
            .slice_table(table, fib.plcfsed)
            .map(|b| parse_sections(word_doc, b))
            .unwrap_or_default();
        let section = sections.first().map(|s| s.props).unwrap_or_default();

        Ok(Self {
            fonts,
            default_fonts,
            dop,
            styles,
            papx_runs,
            chpx_runs,
            lists,
            section,
            sections,
        })
    }

    pub(crate) fn papx_at_fc(&self, fc: u32) -> Option<&DocParaProps> {
        find_fc_run(&self.papx_runs, fc)
    }

    pub(crate) fn chpx_at_fc(&self, fc: u32) -> Option<&DocCharProps> {
        find_fc_run(&self.chpx_runs, fc)
    }

    pub(crate) fn font_name(&self, ftc: u16) -> Option<&str> {
        self.fonts.get(usize::from(ftc)).map(String::as_str)
    }
}

fn find_fc_run<T>(runs: &[FcRun<T>], fc: u32) -> Option<&T> {
    let idx = runs
        .binary_search_by(|r| {
            if fc < r.fc_start {
                std::cmp::Ordering::Greater
            } else if fc >= r.fc_end {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .ok()?;
    Some(&runs[idx].props)
}

fn parse_font_table(bytes: &[u8]) -> Vec<String> {
    if bytes.len() < 4 {
        return Vec::new();
    }
    let (count, mut pos) = if read_u16_le(bytes, 0) == Some(0xFFFF) {
        if bytes.len() < 6 {
            return Vec::new();
        }
        (
            usize::from(read_u16_le(bytes, 2).unwrap_or(0)).min(MAX_DOC_STYLES),
            6usize,
        )
    } else {
        (
            usize::from(read_u16_le(bytes, 0).unwrap_or(0)).min(MAX_DOC_STYLES),
            4usize,
        )
    };
    let mut fonts = Vec::with_capacity(count);
    for _ in 0..count {
        if pos >= bytes.len() {
            break;
        }
        let cb_ffn = usize::from(bytes[pos]);
        let end = pos + 1 + cb_ffn;
        if cb_ffn < 40 || end > bytes.len() {
            break;
        }
        let name_start = pos + 40;
        let name_slice = &bytes[name_start..end];
        let mut units = Vec::new();
        for pair in name_slice.as_chunks::<2>().0 {
            let u = u16::from_le_bytes(*pair);
            if u == 0 {
                break;
            }
            units.push(u);
        }
        fonts.push(decode_utf16_slice(&units));
        pos = end;
    }
    fonts
}

fn parse_dop(bytes: &[u8]) -> DocDocumentProps {
    if bytes.len() < 12 {
        return DocDocumentProps::default();
    }
    let flags0 = read_u16_le(bytes, 0).unwrap_or(0);
    let mirror_margins = (flags0 & 0x0001) != 0;
    let raw_tab = read_u16_le(bytes, 10).unwrap_or(0);
    let default_tab_stop_twips = (raw_tab > 0).then_some(raw_tab);
    let copts60 = if bytes.len() >= 88 {
        read_u16_le(bytes, 84).unwrap_or(0)
    } else {
        read_u16_le(bytes, 8).unwrap_or(0)
    };
    let copts80_hi = if bytes.len() >= 88 {
        read_u16_le(bytes, 86)
    } else {
        None
    };
    DocDocumentProps {
        mirror_margins,
        default_tab_stop_twips,
        no_tab_hang_ind: (copts60 & 0x0001) != 0,
        space_for_ul: (copts60 & 0x1000) == 0,
        ul_trail_space: (copts60 & 0x2000) == 0,
        do_not_leave_backslash_alone: (copts60 & 0x4000) == 0,
        balance_sbcs_dbcs: (copts60 & 0x8000) == 0,
        do_not_expand_shift_return: copts80_hi.is_some_and(|hi| (hi & 0x0010) == 0),
    }
}

fn parse_stsh(bytes: &[u8]) -> Result<(BTreeMap<u16, DocStyleEntry>, DocDefaultFonts), IoError> {
    if bytes.len() < 6 {
        return Ok((BTreeMap::new(), DocDefaultFonts::default()));
    }
    let cb_stshi = usize::from(read_u16_le(bytes, 0).unwrap_or(0));
    let mut pos = 2 + cb_stshi;
    if pos > bytes.len() || cb_stshi < 4 {
        return Ok((BTreeMap::new(), DocDefaultFonts::default()));
    }
    let default_fonts = if cb_stshi >= 18 && bytes.len() >= 20 {
        DocDefaultFonts {
            ftc_ascii: read_u16_le(bytes, 14),
            ftc_east_asia: read_u16_le(bytes, 16),
            ftc_h_ansi: read_u16_le(bytes, 18),
            ftc_cs: if cb_stshi >= 20 && bytes.len() >= 22 {
                read_u16_le(bytes, 20)
            } else {
                None
            },
        }
    } else {
        DocDefaultFonts::default()
    };
    let cstd = usize::from(read_u16_le(bytes, 2).unwrap_or(0));
    if cstd > MAX_DOC_STYLES {
        return Err(IoError::LimitExceeded(format!(
            "DOC style count {cstd} exceeds MAX_DOC_STYLES ({MAX_DOC_STYLES})"
        )));
    }
    let cb_std_base = usize::from(read_u16_le(bytes, 4).unwrap_or(10));
    let mut styles = BTreeMap::new();

    for idx in 0..cstd {
        let Some(cb_std) = read_u16_le(bytes, pos).map(usize::from) else {
            break;
        };
        pos += 2;
        if cb_std == 0 {
            continue;
        }
        let end = pos.saturating_add(cb_std);
        let Some(std_bytes) = bytes.get(pos..end) else {
            break;
        };
        pos = end;
        if std_bytes.len() < cb_std_base.max(10) {
            continue;
        }
        if let Some(entry) = decode_std_entry(idx as u16, std_bytes, cb_std_base) {
            styles.insert(entry.istd, entry);
        }
    }
    Ok((styles, default_fonts))
}

fn decode_std_entry(istd: u16, std_bytes: &[u8], cb_std_base: usize) -> Option<DocStyleEntry> {
    let f0 = read_u16_le(std_bytes, 0)?;
    let sti = f0 & 0x0FFF;
    let f1 = read_u16_le(std_bytes, 2)?;
    let sgc = f1 & 0x000F;
    let istd_base = (f1 >> 4) & 0x0FFF;
    let based_on = (istd_base != 0x0FFF && istd_base != istd).then_some(istd_base);
    let f2 = read_u16_le(std_bytes, 4)?;
    let cupx = usize::from(f2 & 0x000F);

    let mut cur = cb_std_base;
    let name_cch = usize::from(read_u16_le(std_bytes, cur)?);
    cur += 2;
    let name_bytes = name_cch.saturating_mul(2);
    let name_slice = std_bytes.get(cur..cur.checked_add(name_bytes)?)?;
    let units: Vec<u16> = name_slice
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| u16::from_le_bytes(*p))
        .collect();
    let name = decode_utf16_slice(&units);
    // Include null terminator (2 bytes), then 2-byte align.
    cur += name_bytes + 2;
    if !cur.is_multiple_of(2) {
        cur += 1;
    }

    let mut para = DocParaProps::default();
    let mut chp = DocCharProps::default();
    for upx_idx in 0..cupx {
        let Some(cb_upx) = read_u16_le(std_bytes, cur).map(usize::from) else {
            break;
        };
        cur += 2;
        let Some(upx) = std_bytes.get(cur..cur.saturating_add(cb_upx)) else {
            break;
        };
        cur += cb_upx;
        if !cur.is_multiple_of(2) {
            cur += 1;
        }
        if sgc == 1 && upx_idx == 0 && upx.len() >= 2 {
            apply_papx_sprms(&upx[2..], &[], 0, &mut para);
        } else if (sgc == 1 && upx_idx == 1) || (sgc == 2 && upx_idx == 0) {
            apply_chpx_sprms(upx, &mut chp);
        }
    }

    Some(DocStyleEntry {
        istd,
        sti,
        based_on,
        is_para: sgc == 1,
        name,
        pap: para,
        chp,
    })
}

fn parse_papx_fkps(
    word_doc: &[u8],
    plcfbte: &[u8],
    data_stream: &[u8],
) -> Vec<FcRun<DocParaProps>> {
    let Some((_, payload)) = parse_plcf(plcfbte, 4) else {
        return Vec::new();
    };
    let mut runs = Vec::new();
    for pn_bytes in payload.as_chunks::<4>().0 {
        let pn = u32::from_le_bytes(*pn_bytes);
        let off = usize::try_from(pn)
            .unwrap_or(usize::MAX)
            .saturating_mul(FKP_PAGE_SIZE);
        let Some(page) = word_doc.get(off..off.saturating_add(FKP_PAGE_SIZE)) else {
            continue;
        };
        decode_papx_fkp_page(page, data_stream, &mut runs);
    }
    runs.sort_by_key(|r| (r.fc_start, r.fc_end));
    runs
}

fn decode_papx_fkp_page(page: &[u8], data_stream: &[u8], out: &mut Vec<FcRun<DocParaProps>>) {
    let crun = usize::from(page[511]);
    if crun == 0 || (crun + 1) * 4 + crun * 13 > 511 {
        return;
    }
    let bx_base = (crun + 1) * 4;
    for i in 0..crun {
        let fc_start = read_u32_le(page, i * 4).unwrap_or(0);
        let fc_end = read_u32_le(page, (i + 1) * 4).unwrap_or(0);
        if fc_end <= fc_start {
            continue;
        }
        let b_offset = usize::from(page[bx_base + i * 13]) * 2;
        let mut props = DocParaProps::default();
        if b_offset != 0 && b_offset + 2 <= 511 {
            let cb = usize::from(page[b_offset]);
            let (grpprl_start, grpprl_len) = if cb == 0 && b_offset + 2 <= 511 {
                let words = usize::from(page[b_offset + 1]);
                (b_offset + 4, words.saturating_mul(2).saturating_sub(2))
            } else {
                (b_offset + 3, cb.saturating_mul(2).saturating_sub(3))
            };
            if let Some(istd) = read_u16_le(page, grpprl_start.saturating_sub(2)) {
                props.istd = istd;
            }
            if let Some(grpprl) = page.get(grpprl_start..grpprl_start.saturating_add(grpprl_len)) {
                apply_papx_sprms(grpprl, data_stream, 0, &mut props);
            }
        }
        out.push(FcRun {
            fc_start,
            fc_end,
            props,
        });
    }
}

fn parse_chpx_fkps(word_doc: &[u8], plcfbte: &[u8]) -> Vec<FcRun<DocCharProps>> {
    let Some((_, payload)) = parse_plcf(plcfbte, 4) else {
        return Vec::new();
    };
    let mut runs = Vec::new();
    for pn_bytes in payload.as_chunks::<4>().0 {
        let pn = u32::from_le_bytes(*pn_bytes);
        let off = usize::try_from(pn)
            .unwrap_or(usize::MAX)
            .saturating_mul(FKP_PAGE_SIZE);
        let Some(page) = word_doc.get(off..off.saturating_add(FKP_PAGE_SIZE)) else {
            continue;
        };
        decode_chpx_fkp_page(page, &mut runs);
    }
    runs.sort_by_key(|r| (r.fc_start, r.fc_end));
    runs
}

fn decode_chpx_fkp_page(page: &[u8], out: &mut Vec<FcRun<DocCharProps>>) {
    let crun = usize::from(page[511]);
    if crun == 0 || (crun + 1) * 4 + crun > 511 {
        return;
    }
    let rgb_base = (crun + 1) * 4;
    for i in 0..crun {
        let fc_start = read_u32_le(page, i * 4).unwrap_or(0);
        let fc_end = read_u32_le(page, (i + 1) * 4).unwrap_or(0);
        if fc_end <= fc_start {
            continue;
        }
        let b_offset = usize::from(page[rgb_base + i]) * 2;
        let mut props = DocCharProps::default();
        if b_offset != 0 && b_offset < 511 {
            let cb = usize::from(page[b_offset]);
            if let Some(grpprl) = page.get(b_offset + 1..b_offset + 1 + cb) {
                apply_chpx_sprms(grpprl, &mut props);
            }
        }
        out.push(FcRun {
            fc_start,
            fc_end,
            props,
        });
    }
}

fn sprm_operand_len(opcode: u16, rest: &[u8]) -> Option<(usize, usize)> {
    let spra = (opcode >> 13) & 0x7;
    match spra {
        0 | 1 => Some((1, 0)),
        2 | 4 | 5 => Some((2, 0)),
        3 => Some((4, 0)),
        7 => Some((3, 0)),
        6 => {
            if opcode == 0xD608 {
                let len = usize::from(read_u16_le(rest, 0)?) + 1;
                Some((len, 2))
            } else {
                let len = usize::from(*rest.first()?);
                if opcode == 0xC615 && len == 255 && rest.len() >= 4 {
                    let del = usize::from(rest[1]);
                    let add_off = 2 + del * 4;
                    let add = usize::from(*rest.get(add_off)?);
                    return Some((2 + del * 4 + 1 + add * 3, 0));
                }
                Some((len + 1, 1))
            }
        }
        _ => None,
    }
}

fn apply_chpx_sprms(grpprl: &[u8], out: &mut DocCharProps) {
    let mut pos = 0usize;
    while pos + 2 <= grpprl.len() {
        let opcode = u16::from_le_bytes([grpprl[pos], grpprl[pos + 1]]);
        let rest = &grpprl[pos + 2..];
        let Some((total_op_len, _)) = sprm_operand_len(opcode, rest) else {
            break;
        };
        let Some(operand) = rest.get(..total_op_len) else {
            break;
        };
        apply_one_chp_sprm(opcode, operand, out);
        pos += 2 + total_op_len;
    }
}

fn apply_one_chp_sprm(opcode: u16, op: &[u8], out: &mut DocCharProps) {
    let toggle = |b: u8| -> Option<bool> {
        match b {
            0 => Some(false),
            1 => Some(true),
            _ => Some(true),
        }
    };
    match opcode {
        0x0835 => out.bold = toggle(op[0]),
        0x0836 => out.italic = toggle(op[0]),
        0x0837 => out.strike = toggle(op[0]),
        0x083A => out.small_caps = toggle(op[0]),
        0x083B => out.all_caps = toggle(op[0]),
        0x083C => out.vanish = toggle(op[0]),
        0x0855 => out.is_special = op[0] != 0,
        0x085A => out.rtl = toggle(op[0]),
        0x085C => out.bold_cs = toggle(op[0]),
        0x085D => out.italic_cs = toggle(op[0]),
        0x2A53 => out.dstrike = toggle(op[0]),
        0x2A3E => out.underline = Some(op[0]),
        0x2A48 => out.vert_align = Some(op[0]),
        0x2A42 => {
            if let Some(hex) = LEGACY_ICO_RGB.get(usize::from(op[0])) {
                out.color_hex = Some((*hex).to_owned());
            }
        }
        0x2A0C => {
            if let Some(name) = HIGHLIGHT_ICO_NAME.get(usize::from(op[0])) {
                out.highlight = Some(name);
            }
        }
        0x4A43 => out.size_hp = read_u16_le(op, 0),
        0x4A61 => out.size_cs_hp = read_u16_le(op, 0),
        0x4A4F => out.ftc_ascii = read_u16_le(op, 0),
        0x4A50 => out.ftc_east_asia = read_u16_le(op, 0),
        0x4A51 => out.ftc_h_ansi = read_u16_le(op, 0),
        0x4A5E => out.ftc_cs = read_u16_le(op, 0),
        0x6870 if op.len() >= 4 => {
            out.color_hex = Some(format!("{:02X}{:02X}{:02X}", op[0], op[1], op[2]));
        }
        0x6A03 if op.len() >= 4 => {
            out.pic_offset = read_u32_le(op, 0);
        }
        _ => {}
    }
}

fn apply_papx_sprms(grpprl: &[u8], data_stream: &[u8], depth: u8, out: &mut DocParaProps) {
    let mut pos = 0usize;
    while pos + 2 <= grpprl.len() {
        let opcode = u16::from_le_bytes([grpprl[pos], grpprl[pos + 1]]);
        let rest = &grpprl[pos + 2..];
        let Some((total_op_len, hdr_len)) = sprm_operand_len(opcode, rest) else {
            break;
        };
        let Some(operand) = rest.get(..total_op_len) else {
            break;
        };
        apply_one_pap_sprm(opcode, operand, hdr_len, data_stream, depth, out);
        pos += 2 + total_op_len;
    }
}

fn apply_one_pap_sprm(
    opcode: u16,
    op: &[u8],
    hdr_len: usize,
    data_stream: &[u8],
    depth: u8,
    out: &mut DocParaProps,
) {
    match opcode {
        0x4600 => out.istd = read_u16_le(op, 0).unwrap_or(out.istd),
        0x2403 => {
            if !out.jc_is_logical {
                out.jc = Some(op[0]);
            }
        }
        0x2461 => {
            out.jc = Some(op[0]);
            out.jc_is_logical = true;
        }
        0x2441 => out.bidi = Some(op[0] != 0),
        0x2405 => out.keep_lines = Some(op[0] != 0),
        0x2406 => out.keep_next = Some(op[0] != 0),
        0x2407 => out.page_break_before = Some(op[0] != 0),
        0x2416 => out.in_table = op[0] != 0,
        0x2417 => out.is_ttp = op[0] != 0,
        0x260A => out.ilvl = Some(op[0]),
        0x460B => out.ilfo = read_u16_le(op, 0),
        0x2640 => out.outline_lvl = Some(op[0]),
        0x244B => out.is_inner_table_cell = op[0] != 0,
        0x244C => out.is_inner_ttp = op[0] != 0,
        0x6649 => out.itap = read_u32_le(op, 0).unwrap_or(0),
        0x6645 | 0x6646 if depth == 0 => {
            if let Some(off_u32) = read_u32_le(op, 0)
                && let Ok(off) = usize::try_from(off_u32)
                && let Some(cb) = read_u16_le(data_stream, off).map(usize::from)
                && let Some(end) = off.checked_add(2).and_then(|s| s.checked_add(cb))
                && let Some(huge) = data_stream.get(off + 2..end)
            {
                apply_papx_sprms(huge, data_stream, 1, out);
            }
        }
        0x840E | 0x845D => {
            out.right_indent_twips = read_u16_le(op, 0).map(|v| i32::from(v as i16));
        }
        0x840F | 0x845E => {
            out.left_indent_twips = read_u16_le(op, 0).map(|v| i32::from(v as i16));
        }
        0x8411 | 0x8460 => {
            out.first_indent_twips = read_u16_le(op, 0).map(|v| i32::from(v as i16));
        }
        0xA413 => out.space_before_twips = read_u16_le(op, 0),
        0xA414 => out.space_after_twips = read_u16_le(op, 0),
        0x6412 if op.len() >= 4 => {
            let dya = read_u16_le(op, 0).unwrap_or(240) as i16;
            let mult = read_u16_le(op, 2).unwrap_or(1);
            out.line_spacing_raw = Some((dya, mult));
        }
        0xC60D => {
            if let Some(data) = op.get(hdr_len..) {
                apply_tab_changes(data, false, &mut out.tab_stops);
            }
        }
        0xC615 => {
            // Both `cb != 255` (`hdr_len == 1`) and `cb == 255` (`hdr_len == 0`) start at `cDel` at byte 1.
            if let Some(data) = op.get(1..) {
                apply_tab_changes(data, true, &mut out.tab_stops);
            }
        }
        0x3403 | 0x3466 => out.table_cant_split = op[0] != 0,
        0x3404 => out.table_header = op[0] != 0,
        0x5400 | 0x548A => {
            out.table_jc = read_u16_le(op, 0).map(|v| (v & 0xFF) as u8);
        }
        0x9407 => {
            out.table_row_height_twips = read_u16_le(op, 0).map(|v| v as i16);
        }
        0x360D => out.table_float.pc = Some(op[0]),
        0x940E => out.table_float.dxa_abs = read_u16_le(op, 0).map(|v| v as i16),
        0x940F => out.table_float.dya_abs = read_u16_le(op, 0).map(|v| v as i16),
        0x9410 => out.table_float.left_from_text = read_u16_le(op, 0).map(|v| v as i16),
        0x9417 => out.table_float.top_from_text = read_u16_le(op, 0).map(|v| v as i16),
        0x941E => out.table_float.right_from_text = read_u16_le(op, 0).map(|v| v as i16),
        0x941F => out.table_float.bottom_from_text = read_u16_le(op, 0).map(|v| v as i16),
        0xD608 if op.len() > hdr_len + 1 => {
            decode_table_def(
                &op[hdr_len..],
                &mut out.table_col_widths_twips,
                &mut out.table_col_edges_twips,
                &mut out.table_cell_props,
            );
        }
        _ => apply_table_layout_sprm(opcode, op, hdr_len, out),
    }
}

fn apply_cssa_margins(grfbrc: u8, fts_width: u8, w_width: u16, target: &mut DocCellMargins) {
    let val = match fts_width {
        0 => 0,
        3 => w_width,
        _ => return,
    };
    if (grfbrc & 0x01) != 0 {
        target.top = Some(val);
    }
    if (grfbrc & 0x02) != 0 {
        target.left = Some(val);
    }
    if (grfbrc & 0x04) != 0 {
        target.bottom = Some(val);
    }
    if (grfbrc & 0x08) != 0 {
        target.right = Some(val);
    }
}

fn apply_table_layout_sprm(opcode: u16, op: &[u8], hdr_len: usize, out: &mut DocParaProps) {
    match opcode {
        0x3615 => out.table_autofit = op[0] != 0,
        0x560B => out.table_bidi = read_u16_le(op, 0).is_some_and(|v| v != 0),
        0x9602 => out.table_dxa_gap_half = read_u16_le(op, 0).map(|v| v as i16),
        0xD634 => {
            if let Some(data) = op.get(hdr_len..)
                && data.len() >= 6
            {
                let w = read_u16_le(data, 4).unwrap_or(0);
                apply_cssa_margins(data[2], data[3], w, &mut out.table_cell_margins);
            }
        }
        0xD632 => {
            if let Some(data) = op.get(hdr_len..)
                && data.len() >= 6
            {
                let first = usize::from(data[0]).min(MAX_DOC_TABLE_COLS);
                let lim = usize::from(data[1]).min(MAX_DOC_TABLE_COLS);
                let w = read_u16_le(data, 4).unwrap_or(0);
                if first < lim {
                    if out.table_cell_props.len() < lim {
                        out.table_cell_props
                            .resize(lim, DocTableCellProps::default());
                    }
                    for cell in &mut out.table_cell_props[first..lim] {
                        apply_cssa_margins(data[2], data[3], w, &mut cell.margins);
                    }
                }
            }
        }
        _ => apply_frame_sprm(opcode, op, &mut out.frame),
    }
}

fn apply_frame_sprm(opcode: u16, op: &[u8], frame: &mut DocFrameProps) {
    match opcode {
        0x8418 => frame.dxa_abs = read_u16_le(op, 0).map(|v| v as i16),
        0x8419 => frame.dya_abs = read_u16_le(op, 0).map(|v| v as i16),
        0x841A => frame.width_twips = read_u16_le(op, 0).map(|v| v as i16),
        0x261B => {
            let raw = op[0];
            let prev = frame.pc.unwrap_or(0x20);
            let vert = if ((raw >> 4) & 3) == 3 {
                prev & 0x30
            } else {
                raw & 0x30
            };
            let horz = if ((raw >> 6) & 3) == 3 {
                prev & 0xC0
            } else {
                raw & 0xC0
            };
            frame.pc = Some(vert | horz);
        }
        0x2423 => frame.wrap = Some(op[0]),
        0x442B => frame.height_abs_raw = read_u16_le(op, 0),
        0x842E => frame.v_space_twips = read_u16_le(op, 0).map(|v| v as i16),
        0x842F => frame.h_space_twips = read_u16_le(op, 0).map(|v| v as i16),
        0x2430 => frame.lock_anchor = Some(op[0] != 0),
        _ => {}
    }
}

const MAX_DOC_TAB_STOPS: usize = 64;

fn apply_tab_changes(data: &[u8], has_close_tol: bool, stops: &mut Vec<DocTabStop>) {
    let Some(&raw_del) = data.first() else {
        return;
    };
    let c_del = usize::from(raw_del);
    let del_pos_base = 1usize;
    let del_stride = if has_close_tol { 4 } else { 2 };
    let Some(c_add_off) = del_pos_base.checked_add(c_del * del_stride) else {
        return;
    };
    let Some(&raw_add) = data.get(c_add_off) else {
        return;
    };

    for i in 0..c_del {
        let Some(pos_u16) = read_u16_le(data, del_pos_base + i * 2) else {
            return;
        };
        let pos = pos_u16 as i16;
        let tol = if has_close_tol {
            read_u16_le(data, del_pos_base + c_del * 2 + i * 2)
                .map(|v| i32::from(v as i16).abs())
                .unwrap_or(0)
        } else {
            0
        };
        let before_len = stops.len();
        stops.retain(|s| (i32::from(s.pos_twips) - i32::from(pos)).abs() > tol);
        if stops.len() == before_len
            && stops.len() < MAX_DOC_TAB_STOPS
            && !stops.iter().any(|s| s.pos_twips == pos && s.jc == 5)
        {
            stops.push(DocTabStop {
                pos_twips: pos,
                jc: 5,
                leader: 0,
            });
        }
    }

    let c_add = usize::from(raw_add).min(MAX_DOC_TAB_STOPS);
    let add_pos_base = c_add_off + 1;
    let add_tbd_base = add_pos_base + c_add * 2;
    if data.len() < add_tbd_base + c_add {
        return;
    }
    for i in 0..c_add {
        let Some(pos_u16) = read_u16_le(data, add_pos_base + i * 2) else {
            break;
        };
        let pos_twips = pos_u16 as i16;
        let tbd = data[add_tbd_base + i];
        let jc = tbd & 0x07;
        let leader = (tbd >> 3) & 0x07;
        if let Some(existing) = stops.iter_mut().find(|s| s.pos_twips == pos_twips) {
            existing.jc = jc;
            existing.leader = leader;
        } else if stops.len() < MAX_DOC_TAB_STOPS {
            stops.push(DocTabStop {
                pos_twips,
                jc,
                leader,
            });
        }
    }
    stops.sort_by_key(|s| s.pos_twips);
}

fn decode_table_def(
    data: &[u8],
    widths: &mut Vec<i32>,
    edges: &mut Vec<i32>,
    cell_props: &mut Vec<DocTableCellProps>,
) {
    let itc_mac = usize::from(data[0]).min(MAX_DOC_TABLE_COLS);
    let mut centers = Vec::with_capacity(itc_mac + 1);
    for i in 0..=itc_mac {
        let Some(pos) = read_u16_le(data, 1 + i * 2) else {
            return;
        };
        centers.push(i32::from(pos as i16));
    }
    widths.clear();
    edges.clear();
    if cell_props.len() != itc_mac {
        cell_props.resize(itc_mac, DocTableCellProps::default());
    }
    let mut cur = centers.first().copied().unwrap_or(0);
    edges.push(cur);
    for pair in centers.windows(2) {
        let w = (pair[1] - pair[0]).max(180);
        widths.push(w);
        cur = cur.saturating_add(w);
        edges.push(cur);
    }
    let tc_off = 1 + (itc_mac + 1) * 2;
    for (c, cell) in cell_props.iter_mut().enumerate() {
        let Some(grf) = read_u16_le(data, tc_off + c * 20) else {
            cell.vmerge = None;
            cell.valign = None;
            continue;
        };
        cell.vmerge = if (grf & 0x0020) != 0 {
            Some((grf & 0x0040) != 0)
        } else {
            None
        };
        cell.valign = match (grf >> 7) & 0x03 {
            1 => Some(1),
            2 => Some(2),
            _ => None,
        };
    }
}

fn parse_list_tables(
    plf_lst: Option<&[u8]>,
    plf_lfo: Option<&[u8]>,
    data_stream: &[u8],
) -> DocListTables {
    let mut lists = BTreeMap::new();
    let mut lfo_to_lsid = Vec::new();

    if let Some(lst_bytes) = plf_lst
        && lst_bytes.len() >= 2
    {
        let c_lst = usize::from(read_u16_le(lst_bytes, 0).unwrap_or(0)).min(MAX_DOC_STYLES);
        let mut lstf_meta = Vec::with_capacity(c_lst);
        let mut pos = 2usize;
        for _ in 0..c_lst {
            if pos + 28 > lst_bytes.len() {
                break;
            }
            let lsid = read_u32_le(lst_bytes, pos).unwrap_or(0);
            let flags = read_u16_le(lst_bytes, pos + 26).unwrap_or(0);
            let n_levels = if (flags & 0x0001) != 0 {
                1usize
            } else {
                9usize
            };
            lstf_meta.push((lsid, n_levels));
            pos += 28;
        }
        for (lsid, n_levels) in lstf_meta {
            let mut levels = Vec::with_capacity(n_levels);
            for _ in 0..n_levels {
                if pos + 28 > lst_bytes.len() {
                    break;
                }
                let start_at = read_i32_le(lst_bytes, pos).unwrap_or(1);
                let nfc = lst_bytes[pos + 4];
                let jc = lst_bytes[pos + 5] & 0x03;
                let ixch_follow = lst_bytes[pos + 15];
                let cb_grpprl_chpx = usize::from(lst_bytes[pos + 24]);
                let cb_grpprl_papx = usize::from(lst_bytes[pos + 25]);
                let Some(papx_end) = pos
                    .checked_add(28)
                    .and_then(|p| p.checked_add(cb_grpprl_papx))
                else {
                    break;
                };
                let Some(chpx_end) = papx_end.checked_add(cb_grpprl_chpx) else {
                    break;
                };
                if chpx_end > lst_bytes.len() {
                    break;
                }
                let mut pap = DocParaProps::default();
                if cb_grpprl_papx > 0 {
                    apply_papx_sprms(&lst_bytes[pos + 28..papx_end], data_stream, 0, &mut pap);
                }
                pos = chpx_end;
                let text = if pos + 2 <= lst_bytes.len() {
                    let cch = usize::from(read_u16_le(lst_bytes, pos).unwrap_or(0));
                    pos += 2;
                    let byte_len = cch.saturating_mul(2);
                    let s = lst_bytes
                        .get(pos..pos + byte_len)
                        .map(|sl| {
                            let units: Vec<u16> = sl
                                .as_chunks::<2>()
                                .0
                                .iter()
                                .map(|p| u16::from_le_bytes(*p))
                                .collect();
                            decode_utf16_slice(&units)
                        })
                        .unwrap_or_default();
                    pos += byte_len;
                    s
                } else {
                    String::new()
                };
                levels.push(DocListLevel {
                    nfc,
                    start_at,
                    jc,
                    ixch_follow,
                    text,
                    pap,
                });
            }
            if !levels.is_empty() {
                lists.insert(lsid, levels);
            }
        }
    }

    if let Some(lfo_bytes) = plf_lfo
        && lfo_bytes.len() >= 4
    {
        let c_lfo = usize::try_from(read_u32_le(lfo_bytes, 0).unwrap_or(0))
            .unwrap_or(0)
            .min(MAX_DOC_STYLES);
        for i in 0..c_lfo {
            let off = 4 + i * 16;
            if let Some(lsid) = read_u32_le(lfo_bytes, off) {
                lfo_to_lsid.push(lsid);
            }
        }
    }

    DocListTables { lists, lfo_to_lsid }
}

fn parse_sections(word_doc: &[u8], plcfsed: &[u8]) -> Vec<DocSectionRange> {
    let Some((cps, payload)) = parse_plcf(plcfsed, 12) else {
        return Vec::new();
    };
    let count = (payload.len() / 12).min(MAX_DOC_STYLES);
    let mut sections = Vec::with_capacity(count);
    for i in 0..count {
        let mut props = DocSectionProps::default();
        let fc_sepx = read_u32_le(payload, i * 12 + 2).unwrap_or(u32::MAX);
        if fc_sepx != u32::MAX {
            decode_sepx_at(word_doc, fc_sepx, &mut props);
        }
        sections.push(DocSectionRange {
            end_cp: cps[i + 1],
            props,
        });
    }
    sections
}

fn decode_sepx_at(word_doc: &[u8], fc_sepx: u32, section: &mut DocSectionProps) {
    let off = usize::try_from(fc_sepx).unwrap_or(usize::MAX);
    let Some(cb) = read_u16_le(word_doc, off).map(usize::from) else {
        return;
    };
    let Some(grpprl) = word_doc.get(off + 2..off + 2 + cb) else {
        return;
    };
    let mut pos = 0usize;
    while pos + 2 <= grpprl.len() {
        let opcode = u16::from_le_bytes([grpprl[pos], grpprl[pos + 1]]);
        let rest = &grpprl[pos + 2..];
        let Some((len, _)) = sprm_operand_len(opcode, rest) else {
            break;
        };
        let Some(op) = rest.get(..len) else {
            break;
        };
        match opcode {
            0x3009 => section.bkc = op[0],
            0x3019 => section.col_sep = op[0] != 0,
            0x301D => section.landscape = op[0] == 2,
            0x3228 => section.bidi = op[0] != 0,
            0x500B => {
                if let Some(v) = read_u16_le(op, 0) {
                    section.col_count = (v as i16).clamp(0, 44) as u16 + 1;
                }
            }
            0x900C => {
                if let Some(v) = read_u16_le(op, 0) {
                    section.col_space = (v as i16).max(0) as u16;
                }
            }
            0xB017 => section.mar_header = read_u16_le(op, 0).unwrap_or(section.mar_header),
            0xB018 => section.mar_footer = read_u16_le(op, 0).unwrap_or(section.mar_footer),
            0xB01F => section.width_twips = read_u16_le(op, 0).unwrap_or(section.width_twips),
            0xB020 => section.height_twips = read_u16_le(op, 0).unwrap_or(section.height_twips),
            0xB021 => section.mar_left = read_u16_le(op, 0).unwrap_or(section.mar_left),
            0xB022 => section.mar_right = read_u16_le(op, 0).unwrap_or(section.mar_right),
            0x9023 | 0xB023 => {
                section.mar_top = read_u16_le(op, 0).map_or(section.mar_top, |v| v as i16);
            }
            0x9024 | 0xB024 => {
                section.mar_bottom = read_u16_le(op, 0).map_or(section.mar_bottom, |v| v as i16);
            }
            _ => {}
        }
        pos += 2 + len;
    }
}

#[cfg(test)]
mod tests;
