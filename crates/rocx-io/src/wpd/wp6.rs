//! WordPerfect 6/7/8/9/X (major version `2`) prefix packet and stream parser.

use std::collections::BTreeMap;

use crate::IoError;
use crate::limits::{MAX_WPD_BYTES, MAX_WPD_DEPTH, MAX_WPD_PACKETS, MAX_WPD_TABLE_COLS};
use crate::wpd::builder::{
    WpdAlign, WpdBlock, WpdDocumentAst, WpdInline, WpdMetadata, WpdStreamBuilder,
};
use crate::wpd::charset::map_wp_char;

struct Wp6Prefix {
    fonts: Vec<String>,
    text_packets: BTreeMap<u16, (usize, usize)>,
    metadata: WpdMetadata,
}

pub(crate) fn parse_wp6(bytes: &[u8], doc_offset: usize) -> Result<WpdDocumentAst, IoError> {
    let prefix = parse_prefix_packets(bytes, doc_offset)?;
    let mut ctx = Wp6DecodeCtx {
        bytes,
        prefix: &prefix,
        footnotes: Vec::new(),
        endnotes: Vec::new(),
        headers: Vec::new(),
        footers: Vec::new(),
        note_seq: 0,
        active_packets: Vec::new(),
        packet_expansions: 0,
        decoded_bytes: 0,
    };
    let blocks = decode_wp6_slice(&mut ctx, doc_offset, bytes.len(), 0)?;
    Ok(WpdDocumentAst {
        blocks,
        footnotes: ctx.footnotes,
        endnotes: ctx.endnotes,
        headers: ctx.headers,
        footers: ctx.footers,
        metadata: prefix.metadata,
    })
}

struct Wp6DecodeCtx<'a> {
    bytes: &'a [u8],
    prefix: &'a Wp6Prefix,
    footnotes: Vec<(u32, Vec<WpdBlock>)>,
    endnotes: Vec<(u32, Vec<WpdBlock>)>,
    headers: Vec<Vec<WpdBlock>>,
    footers: Vec<Vec<WpdBlock>>,
    note_seq: u32,
    active_packets: Vec<u16>,
    packet_expansions: usize,
    decoded_bytes: usize,
}

fn parse_prefix_packets(bytes: &[u8], doc_offset: usize) -> Result<Wp6Prefix, IoError> {
    let mut prefix = Wp6Prefix {
        fonts: Vec::new(),
        text_packets: BTreeMap::new(),
        metadata: WpdMetadata::default(),
    };
    let raw_hdr_val = read_u16_le(bytes, 14).unwrap_or(0) as usize;
    let (index_start, packet_count, type_at_offset_1) = if raw_hdr_val >= 16
        && raw_hdr_val + 14 <= doc_offset
        && bytes.get(raw_hdr_val) == Some(&0x02)
    {
        let count = read_u16_le(bytes, raw_hdr_val + 2).unwrap_or(0) as usize;
        (raw_hdr_val + 14, count, true)
    } else {
        (16usize, raw_hdr_val, false)
    };
    let capped = packet_count.min(MAX_WPD_PACKETS);

    for pid in 0..capped {
        let off = index_start + pid * 14;
        if off + 14 > bytes.len() || off + 14 > doc_offset {
            break;
        }
        let packet_type = if type_at_offset_1 {
            bytes[off + 1]
        } else {
            bytes[off]
        };
        let packet_size = read_u32_le(bytes, off + 6).unwrap_or(0) as usize;
        let data_off = read_u32_le(bytes, off + 10).unwrap_or(0) as usize;
        if packet_size == 0 || data_off < 16 {
            continue;
        }
        let Some(end) = data_off
            .checked_add(packet_size)
            .filter(|&e| e <= doc_offset)
        else {
            continue;
        };
        let payload = &bytes[data_off..end];
        match packet_type {
            0x0F => {
                if let Some(name) = decode_font_descriptor(payload) {
                    prefix.fonts.push(name);
                }
            }
            0x11 => {
                prefix.text_packets.insert(pid as u16, (data_off, end));
            }
            0x13 => parse_doc_summary(payload, &mut prefix.metadata),
            _ => {}
        }
    }
    Ok(prefix)
}

fn decode_font_descriptor(payload: &[u8]) -> Option<String> {
    // WP6 Font Descriptor Packet stores Pascal/C-like name bytes after header fields.
    if payload.len() < 12 {
        return None;
    }
    let name_len = usize::from(payload[8]).min(payload.len().saturating_sub(10));
    let slice = payload.get(10..10 + name_len)?;
    let s: String = slice
        .iter()
        .take_while(|&&b| b != 0)
        .filter(|&&b| (0x20..=0x7E).contains(&b))
        .map(|&b| char::from(b))
        .collect();
    (!s.trim().is_empty()).then(|| s.trim().to_owned())
}

fn parse_doc_summary(payload: &[u8], meta: &mut WpdMetadata) {
    // WP6 Document Summary packet (0x13): sequence of tag_u16 + len_u16 + WP text bytes.
    let mut pos = 0usize;
    let mut steps = 0usize;
    while pos + 4 <= payload.len() && steps < 64 {
        steps += 1;
        let tag = read_u16_le(payload, pos).unwrap_or(0);
        let len = usize::from(read_u16_le(payload, pos + 2).unwrap_or(0));
        if len < 4 || pos + len > payload.len() {
            break;
        }
        let val = decode_ascii_clean(&payload[pos + 4..pos + len]);
        if !val.is_empty() {
            match tag {
                1 | 2 => meta.title = Some(val),
                3 => meta.subject = Some(val),
                4 => meta.author = Some(val),
                6 => meta.keywords = Some(val),
                7 => meta.summary = Some(val),
                _ => {}
            }
        }
        pos += len;
    }
}

fn decode_ascii_clean(bytes: &[u8]) -> String {
    bytes
        .iter()
        .filter(|&&b| (0x20..=0x7E).contains(&b))
        .map(|&b| char::from(b))
        .collect::<String>()
        .trim()
        .to_owned()
}

fn decode_wp6_slice(
    ctx: &mut Wp6DecodeCtx<'_>,
    start: usize,
    end: usize,
    depth: usize,
) -> Result<Vec<WpdBlock>, IoError> {
    if depth > MAX_WPD_DEPTH {
        return Err(IoError::LimitExceeded(
            "WordPerfect packet nesting depth exceeded MAX_WPD_DEPTH".to_owned(),
        ));
    }
    let bytes = ctx.bytes;
    let end = end.min(bytes.len());
    let mut builder = WpdStreamBuilder::new();
    let mut pos = start;

    while pos < end {
        let b = bytes[pos];
        match b {
            0x01..=0x7F => {
                builder.push_char(char::from(b));
                pos += 1;
            }
            0x80 => {
                builder.push_char(' ');
                pos += 1;
            }
            0x81 | 0x82 => {
                builder.push_char('\u{00A0}');
                pos += 1;
            }
            0x83..=0x87 => {
                builder.push_char('-');
                pos += 1;
            }
            0xCC | 0xCD => {
                builder.end_paragraph();
                pos += 1;
            }
            0xCE => {
                builder.push_inline(WpdInline::SoftBreak);
                pos += 1;
            }
            0xCF => {
                builder.push_inline(WpdInline::PageBreak);
                pos += 1;
            }
            0xD0..=0xEF => {
                let Some(next) = handle_var_group(ctx, &mut builder, pos, end, depth)? else {
                    break;
                };
                pos = next;
            }
            0xF0..=0xFF => {
                let Some(next) = handle_fixed_group(&mut builder, bytes, pos, end) else {
                    break;
                };
                pos = next;
            }
            _ => pos += 1,
        }
    }

    Ok(builder.finish())
}

fn handle_fixed_group(
    builder: &mut WpdStreamBuilder,
    bytes: &[u8],
    pos: usize,
    end: usize,
) -> Option<usize> {
    let code = bytes[pos];
    let len = wp6_fixed_len(code);
    let next = pos.checked_add(len).filter(|&e| e <= end)?;
    match code {
        0xF0 if len >= 3 => {
            if let Some(ch) = map_wp_char(bytes[pos + 2], bytes[pos + 1]) {
                builder.push_char(ch);
            }
        }
        0xF2 if len >= 2 => toggle_attr(&mut builder.cur_char, bytes[pos + 1], true),
        0xF3 if len >= 2 => toggle_attr(&mut builder.cur_char, bytes[pos + 1], false),
        _ => {}
    }
    Some(next)
}

fn wp6_fixed_len(code: u8) -> usize {
    match code {
        0xF0 | 0xF1 => 4,
        0xF2 | 0xF3 => 3,
        0xF4 | 0xF5 => 3,
        0xF6..=0xF8 => 4,
        0xF9..=0xFC => 5,
        0xFD | 0xFE => 6,
        0xFF => 8,
        _ => 1,
    }
}

fn handle_var_group(
    ctx: &mut Wp6DecodeCtx<'_>,
    builder: &mut WpdStreamBuilder,
    pos: usize,
    end: usize,
    depth: usize,
) -> Result<Option<usize>, IoError> {
    let bytes = ctx.bytes;
    if pos + 4 > end {
        return Ok(None);
    }
    let group = bytes[pos];
    let subgroup = bytes[pos + 1];
    let size = usize::from(read_u16_le(bytes, pos + 2).unwrap_or(0));
    if size < 4 {
        return Ok(None);
    }
    let Some(next) = pos.checked_add(size).filter(|&e| e <= end) else {
        return Ok(None);
    };
    let payload = &bytes[pos..next];

    match group {
        0xD0 => handle_eol_group(builder, subgroup),
        0xD3 => handle_para_group(builder, subgroup, payload),
        0xD4 => handle_char_group(builder, ctx.prefix, subgroup, payload),
        0xD6 => handle_header_footer_group(ctx, subgroup, payload, depth)?,
        0xD7 => handle_note_group(ctx, builder, subgroup, payload, depth)?,
        0xE0 => builder.push_inline(WpdInline::Tab(builder.cur_char.clone())),
        0xE3 => handle_table_def(builder, subgroup, payload),
        _ => {}
    }
    Ok(Some(next))
}

fn handle_eol_group(builder: &mut WpdStreamBuilder, subgroup: u8) {
    match subgroup {
        4 | 5 | 22 => builder.end_paragraph(),
        14 | 15 => builder.push_inline(WpdInline::PageBreak),
        16 | 17 => builder.next_table_cell(),
        18 | 19 => builder.next_table_row(),
        20 | 21 => builder.end_table(),
        _ => builder.push_inline(WpdInline::SoftBreak),
    }
}

fn handle_para_group(builder: &mut WpdStreamBuilder, subgroup: u8, payload: &[u8]) {
    if subgroup == 5 {
        let raw_align = if payload.len() == 11 {
            payload.get(10).copied()
        } else {
            payload.get(7).copied()
        };
        if let Some(val) = raw_align {
            builder.cur_para.align = match val & 0x07 {
                1 => WpdAlign::Justify,
                2 => WpdAlign::Center,
                3 => WpdAlign::Right,
                _ => WpdAlign::Left,
            };
        }
    } else if (subgroup == 0 || subgroup == 1)
        && let Some(wpu) = read_u16_le(payload, 10)
    {
        let twips = i32::from(wpu) * 1440 / 1200;
        if subgroup == 0 {
            builder.cur_para.left_indent_twips = Some(twips);
        } else {
            builder.cur_para.right_indent_twips = Some(twips);
        }
    }
}

fn handle_char_group(
    builder: &mut WpdStreamBuilder,
    prefix: &Wp6Prefix,
    subgroup: u8,
    payload: &[u8],
) {
    match subgroup {
        0 => {
            if let Some(pid) = read_u16_le(payload, 10)
                && let Some(name) = prefix.fonts.get(usize::from(pid))
            {
                builder.cur_char.font_name = Some(name.clone());
            }
        }
        1 => {
            if let Some(sz) = read_u16_le(payload, 10).filter(|&v| v > 0) {
                // WP6 font size stored in 1/3600 inch or 1/2-point units.
                builder.cur_char.size_hp = Some((sz / 25).clamp(8, 288));
            }
        }
        4 => {
            if payload.len() >= 13 {
                builder.cur_char.color_hex = Some(format!(
                    "{:02X}{:02X}{:02X}",
                    payload[10], payload[11], payload[12]
                ));
            }
        }
        20 | 21 => {
            if let Some(&attr) = payload.get(10) {
                toggle_attr(&mut builder.cur_char, attr, subgroup == 20);
            }
        }
        _ => {}
    }
}

fn decode_referenced_packet(
    ctx: &mut Wp6DecodeCtx<'_>,
    payload: &[u8],
    depth: usize,
) -> Result<Option<Vec<WpdBlock>>, IoError> {
    let Some(pid) = find_packet_pid_ref(payload) else {
        return Ok(None);
    };
    let Some(&(s, e)) = ctx.prefix.text_packets.get(&pid) else {
        return Ok(None);
    };
    if ctx.active_packets.contains(&pid) {
        return Err(IoError::LimitExceeded(format!(
            "WordPerfect cyclic text packet reference (pid={pid})"
        )));
    }
    ctx.packet_expansions = ctx.packet_expansions.saturating_add(1);
    if ctx.packet_expansions > MAX_WPD_PACKETS {
        return Err(IoError::LimitExceeded(format!(
            "WordPerfect packet expansions exceeded MAX_WPD_PACKETS ({MAX_WPD_PACKETS})"
        )));
    }
    let slice_len = e.saturating_sub(s);
    ctx.decoded_bytes = ctx.decoded_bytes.saturating_add(slice_len);
    if ctx.decoded_bytes > MAX_WPD_BYTES {
        return Err(IoError::LimitExceeded(format!(
            "WordPerfect expanded packet bytes exceeded MAX_WPD_BYTES ({MAX_WPD_BYTES})"
        )));
    }
    ctx.active_packets.push(pid);
    let res = decode_wp6_slice(ctx, s, e, depth + 1);
    ctx.active_packets.pop();
    res.map(Some)
}

fn handle_header_footer_group(
    ctx: &mut Wp6DecodeCtx<'_>,
    subgroup: u8,
    payload: &[u8],
    depth: usize,
) -> Result<(), IoError> {
    let Some(blocks) = decode_referenced_packet(ctx, payload, depth)? else {
        return Ok(());
    };
    if subgroup <= 1 {
        ctx.headers.push(blocks);
    } else if subgroup <= 3 {
        ctx.footers.push(blocks);
    }
    Ok(())
}

fn handle_note_group(
    ctx: &mut Wp6DecodeCtx<'_>,
    builder: &mut WpdStreamBuilder,
    subgroup: u8,
    payload: &[u8],
    depth: usize,
) -> Result<(), IoError> {
    let Some(blocks) = decode_referenced_packet(ctx, payload, depth)? else {
        return Ok(());
    };
    ctx.note_seq = ctx.note_seq.saturating_add(1);
    let id = ctx.note_seq;
    if subgroup == 0 {
        ctx.footnotes.push((id, blocks));
        builder.push_inline(WpdInline::FootnoteRef(id));
    } else if subgroup == 1 {
        ctx.endnotes.push((id, blocks));
        builder.push_inline(WpdInline::EndnoteRef(id));
    }
    Ok(())
}

fn find_packet_pid_ref(payload: &[u8]) -> Option<u16> {
    // WP6 variable groups with prefix packet links carry flags + num_pids + pid list at offset 5+.
    if payload.len() >= 8 {
        let num_pids = usize::from(payload[5]);
        if num_pids > 0 && payload.len() >= 8 {
            return read_u16_le(payload, 6);
        }
    }
    None
}

fn handle_table_def(builder: &mut WpdStreamBuilder, subgroup: u8, payload: &[u8]) {
    if subgroup != 0 {
        return;
    }
    let cols = usize::from(*payload.get(10).unwrap_or(&0)).clamp(1, MAX_WPD_TABLE_COLS);
    let mut widths = Vec::with_capacity(cols);
    for c in 0..cols {
        let off = 12 + c * 2;
        let w = read_u16_le(payload, off)
            .map(|v| i32::from(v) * 1440 / 1200)
            .unwrap_or(2400);
        widths.push(w.max(360));
    }
    builder.begin_table(widths);
}

fn toggle_attr(ch: &mut crate::wpd::builder::WpdCharState, attr: u8, on: bool) {
    match attr {
        0 => ch.size_scale_pct = on.then_some(200),
        1 => ch.size_scale_pct = on.then_some(150),
        2 => ch.size_scale_pct = on.then_some(120),
        3 => ch.size_scale_pct = on.then_some(80),
        4 => ch.size_scale_pct = on.then_some(65),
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

fn read_u16_le(bytes: &[u8], off: usize) -> Option<u16> {
    let s = bytes.get(off..off.checked_add(2)?)?;
    Some(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32_le(bytes: &[u8], off: usize) -> Option<u32> {
    let s = bytes.get(off..off.checked_add(4)?)?;
    Some(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
