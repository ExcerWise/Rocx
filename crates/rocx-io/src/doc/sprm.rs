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
        self.top.is_none() && self.left.is_none() && self.bottom.is_none() && self.right.is_none()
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

mod list_tables;
#[cfg(test)]
use self::list_tables::{apply_chpx_sprms, apply_papx_sprms, decode_sepx_at, sprm_operand_len};
use self::list_tables::{
    find_fc_run, parse_chpx_fkps, parse_dop, parse_font_table, parse_list_tables, parse_papx_fkps,
    parse_sections, parse_stsh,
};

const MAX_DOC_TAB_STOPS: usize = 64;

#[cfg(test)]
mod tests;
