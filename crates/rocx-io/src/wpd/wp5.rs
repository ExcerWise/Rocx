//! WordPerfect 5.0 / 5.1 / 5.2 (major version `0`) binary stream parser.

use crate::IoError;
use crate::limits::MAX_WPD_TABLE_COLS;
use crate::wpd::builder::{WpdAlign, WpdCharState, WpdDocumentAst, WpdInline, WpdStreamBuilder};
use crate::wpd::charset::map_wp_char;

pub(crate) fn parse_wp5(bytes: &[u8], doc_offset: usize) -> Result<WpdDocumentAst, IoError> {
    let mut builder = WpdStreamBuilder::new();
    let end = bytes.len();
    let mut pos = doc_offset;

    while pos < end {
        let b = bytes[pos];
        match b {
            0x20..=0x7E => {
                builder.push_char(char::from(b));
                pos += 1;
            }
            0x0A => {
                builder.end_paragraph();
                pos += 1;
            }
            0x0B | 0x0C => {
                builder.push_inline(WpdInline::PageBreak);
                pos += 1;
            }
            0x0D => {
                builder.push_inline(WpdInline::SoftBreak);
                pos += 1;
            }
            0xA0 => {
                builder.push_char('\u{00A0}');
                pos += 1;
            }
            0xA9 => {
                builder.push_char('-');
                pos += 1;
            }
            0xC0 => {
                let Some(next) = pos.checked_add(4).filter(|&e| e <= end) else {
                    break;
                };
                if let Some(ch) = map_wp_char(bytes[pos + 1], bytes[pos + 2]) {
                    builder.push_char(ch);
                }
                pos = next;
            }
            0xC1 => {
                let Some(next) = pos.checked_add(9).filter(|&e| e <= end) else {
                    break;
                };
                builder.push_inline(WpdInline::Tab(builder.cur_char.clone()));
                pos = next;
            }
            0xC3 | 0xC4 => {
                let Some(next) = pos.checked_add(3).filter(|&e| e <= end) else {
                    break;
                };
                toggle_wp5_attr(&mut builder.cur_char, bytes[pos + 1], b == 0xC3);
                pos = next;
            }
            0xC2 => pos = pos.saturating_add(11).min(end),
            0xC5..=0xCF => {
                let len = wp5_fixed_len(b);
                let Some(next) = pos.checked_add(len).filter(|&e| e <= end) else {
                    break;
                };
                pos = next;
            }
            0xD0..=0xFF => {
                let Some(next) = handle_wp5_var(&mut builder, bytes, pos, end) else {
                    break;
                };
                pos = next;
            }
            _ => pos += 1,
        }
    }

    Ok(WpdDocumentAst {
        blocks: builder.finish(),
        ..WpdDocumentAst::default()
    })
}

fn wp5_fixed_len(code: u8) -> usize {
    match code {
        0xC5 => 5,
        0xC6 | 0xC7 => 6,
        _ => 4,
    }
}

fn handle_wp5_var(
    builder: &mut WpdStreamBuilder,
    bytes: &[u8],
    pos: usize,
    end: usize,
) -> Option<usize> {
    if pos + 4 > end {
        return None;
    }
    let group = bytes[pos];
    let subgroup = bytes[pos + 1];
    let size = usize::from(u16::from_le_bytes([bytes[pos + 2], bytes[pos + 3]]));
    if size < 4 {
        return None;
    }
    // Real WP 5.x variable groups store `size` bytes after the 4-byte prefix ending with `[size_le, subgroup, group]`.
    let total = if pos
        .checked_add(4 + size)
        .is_some_and(|e| e <= end && bytes[e - 1] == group)
    {
        4 + size
    } else {
        size
    };
    let next = pos.checked_add(total).filter(|&e| e <= end)?;
    let payload = &bytes[pos..next];

    match group {
        0xD0 => {
            if subgroup == 5 && payload.len() > 6 {
                builder.cur_para.align = match payload[6] & 0x03 {
                    1 => WpdAlign::Justify,
                    2 => WpdAlign::Center,
                    3 => WpdAlign::Right,
                    _ => WpdAlign::Left,
                };
            }
        }
        0xD1 => {
            if subgroup == 0 && payload.len() >= 8 {
                let sz = u16::from_le_bytes([payload[6], payload[7]]);
                if sz > 0 {
                    builder.cur_char.size_hp = Some((sz / 25).clamp(8, 288));
                }
            }
        }
        0xD2 => {
            if subgroup == 0 {
                let cols = usize::from(*payload.get(6).unwrap_or(&1)).clamp(1, MAX_WPD_TABLE_COLS);
                builder.begin_table(vec![2400; cols]);
            }
        }
        0xD4 => match subgroup {
            16 | 17 => builder.next_table_cell(),
            18 | 19 => builder.next_table_row(),
            20 | 21 => builder.end_table(),
            _ => {}
        },
        _ => {}
    }
    Some(next)
}

fn toggle_wp5_attr(ch: &mut WpdCharState, attr: u8, on: bool) {
    match attr {
        0..=4 => ch.size_scale_pct = on.then_some(120),
        5 => ch.superscript = on,
        6 => ch.subscript = on,
        8 => ch.italic = on,
        11 => ch.double_underline = on,
        12 => ch.bold = on,
        13 => ch.strike = on,
        14 => ch.underline = on,
        15 => ch.small_caps = on,
        _ => {}
    }
}
