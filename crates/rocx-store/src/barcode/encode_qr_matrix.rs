use super::{
    BarcodeSymbology, CODE128_MAX_CHARS, CODE128_PATTERNS, CODE128_STOP_PATTERN, GF256, Gf256,
    QR_EC_SPECS, QR_MAX_PAYLOAD_BYTES, QrEcSpec, QrErrorCorrection, QrMatrix, StoreRejection,
};

/// Canonical string ID for a [`BarcodeSymbology`].
#[must_use]
pub const fn symbology_id_str(symbology: BarcodeSymbology) -> &'static str {
    match symbology {
        BarcodeSymbology::QrCode => "qrCode",
        BarcodeSymbology::Code128 => "code128",
        BarcodeSymbology::Ean13 => "ean13",
        BarcodeSymbology::Code39 => "code39",
    }
}

/// Parses a [`BarcodeSymbology`] from string IDs/aliases (`qrCode`, `code128`, `ean13`, `code39`).
#[must_use]
pub fn parse_symbology_str(raw: &str) -> Option<BarcodeSymbology> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "qr" | "qrcode" | "qr_code" | "qr-code" => Some(BarcodeSymbology::QrCode),
        "code128" | "code_128" | "code-128" | "c128" => Some(BarcodeSymbology::Code128),
        "ean13" | "ean_13" | "ean-13" => Some(BarcodeSymbology::Ean13),
        "code39" | "code_39" | "code-39" | "c39" => Some(BarcodeSymbology::Code39),
        _ => None,
    }
}

/// Canonical string ID for a [`QrErrorCorrection`] level (`"L"`, `"M"`, `"Q"`, `"H"`).
#[must_use]
pub const fn ec_level_id_str(ec: QrErrorCorrection) -> &'static str {
    match ec {
        QrErrorCorrection::L => "L",
        QrErrorCorrection::M => "M",
        QrErrorCorrection::Q => "Q",
        QrErrorCorrection::H => "H",
    }
}

/// Parses a [`QrErrorCorrection`] level (`L`, `M`, `Q`, `H`, case-insensitive).
#[must_use]
pub fn parse_ec_level_str(raw: &str) -> Option<QrErrorCorrection> {
    match raw.trim().to_ascii_uppercase().as_str() {
        "L" => Some(QrErrorCorrection::L),
        "M" => Some(QrErrorCorrection::M),
        "Q" => Some(QrErrorCorrection::Q),
        "H" => Some(QrErrorCorrection::H),
        _ => None,
    }
}

/// Normalizes a 6-digit RGB hex color (`"RRGGBB"` or `"#RRGGBB"`) into uppercase `"RRGGBB"`.
pub fn normalize_hex_rgb(raw: &str) -> Result<String, StoreRejection> {
    let trimmed = raw.trim();
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(hex.to_ascii_uppercase())
    } else {
        Err(StoreRejection::InvalidArgs(format!(
            "barcode color `{raw}` must be 6-digit RGB hex"
        )))
    }
}

pub(super) const fn ec_index(ec: QrErrorCorrection) -> usize {
    match ec {
        QrErrorCorrection::L => 0,
        QrErrorCorrection::M => 1,
        QrErrorCorrection::Q => 2,
        QrErrorCorrection::H => 3,
    }
}

pub(super) const fn qr_count_bits(version: u8) -> usize {
    if version <= 9 { 8 } else { 16 }
}

pub(super) const fn qr_remainder_bits(version: u8) -> usize {
    match version {
        2..=6 => 7,
        _ => 0,
    }
}

pub(super) const fn qr_alignment_centers(version: u8) -> &'static [usize] {
    match version {
        2 => &[6, 18],
        3 => &[6, 22],
        4 => &[6, 26],
        5 => &[6, 30],
        6 => &[6, 34],
        7 => &[6, 22, 38],
        8 => &[6, 24, 42],
        9 => &[6, 26, 46],
        10 => &[6, 28, 50],
        _ => &[],
    }
}

pub(super) fn select_qr_version(
    byte_len: usize,
    ec: QrErrorCorrection,
) -> Result<QrEcSpec, StoreRejection> {
    if byte_len == 0 || byte_len > QR_MAX_PAYLOAD_BYTES {
        return Err(StoreRejection::InvalidArgs(format!(
            "QR payload byte length {byte_len} must be in 1..={QR_MAX_PAYLOAD_BYTES}"
        )));
    }
    let idx = ec_index(ec);
    for row in &QR_EC_SPECS {
        let spec = row[idx];
        let header_bits = 4 + qr_count_bits(spec.version);
        let available_bits = spec.total_data_cw() * 8;
        if header_bits + byte_len * 8 <= available_bits {
            return Ok(spec);
        }
    }
    Err(StoreRejection::InvalidArgs(format!(
        "QR payload ({byte_len} bytes) exceeds Version 10 capacity at error correction `{}`",
        ec_level_id_str(ec)
    )))
}

pub(super) const fn build_gf256() -> Gf256 {
    let mut exp = [0u8; 512];
    let mut log = [0u8; 256];
    let mut val = 1u16;
    let mut i = 0usize;
    while i < 255 {
        exp[i] = val as u8;
        exp[i + 255] = val as u8;
        log[val as usize] = i as u8;
        val <<= 1;
        if val >= 256 {
            val ^= 0x11D;
        }
        i += 1;
    }
    exp[510] = exp[0];
    exp[511] = exp[1];
    Gf256 { exp, log }
}

#[inline]
pub(super) const fn gf_mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    let idx = (GF256.log[a as usize] as usize) + (GF256.log[b as usize] as usize);
    GF256.exp[idx]
}

pub(super) fn rs_generator_poly(degree: usize) -> Vec<u8> {
    let mut poly = Vec::with_capacity(degree + 1);
    poly.push(1);
    for &root in GF256.exp.iter().take(degree) {
        poly.push(0);
        for j in (1..poly.len()).rev() {
            poly[j] ^= gf_mul(poly[j - 1], root);
        }
    }
    poly
}

pub(super) fn rs_compute_ec(data: &[u8], ec_len: usize) -> Vec<u8> {
    let gen_poly = rs_generator_poly(ec_len);
    let mut rem = vec![0u8; ec_len];
    for &byte in data {
        let factor = byte ^ rem[0];
        rem.copy_within(1.., 0);
        rem[ec_len - 1] = 0;
        for (slot, &coeff) in rem.iter_mut().zip(gen_poly[1..].iter()) {
            *slot ^= gf_mul(coeff, factor);
        }
    }
    rem
}

/// Verifies Reed-Solomon syndrome == 0 across roots `alpha^0..alpha^(ec_len-1)` in `GF(256)` (`0x11D`).
#[must_use]
pub fn verify_gf256_rs_syndrome(codewords: &[u8], ec_len: usize) -> bool {
    for &root in GF256.exp.iter().take(ec_len) {
        let mut acc = 0u8;
        for &cw in codewords {
            acc = gf_mul(acc, root) ^ cw;
        }
        if acc != 0 {
            return false;
        }
    }
    true
}

pub(super) fn push_bits(bits: &mut Vec<bool>, value: usize, count: usize) {
    for shift in (0..count).rev() {
        bits.push(((value >> shift) & 1) != 0);
    }
}

pub(super) fn encode_qr_data_codewords(payload: &[u8], spec: QrEcSpec) -> Vec<u8> {
    let total_cw = spec.total_data_cw();
    let total_bits = total_cw * 8;
    let mut bits = Vec::with_capacity(total_bits);
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, payload.len(), qr_count_bits(spec.version));
    for &b in payload {
        push_bits(&mut bits, usize::from(b), 8);
    }
    let term_len = (total_bits - bits.len()).min(4);
    bits.resize(bits.len() + term_len, false);
    while bits.len() % 8 != 0 {
        bits.push(false);
    }
    let mut codewords = Vec::with_capacity(total_cw);
    for chunk in bits.as_chunks::<8>().0 {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | u8::from(bit);
        }
        codewords.push(byte);
    }
    let mut pad_toggle = false;
    while codewords.len() < total_cw {
        codewords.push(if pad_toggle { 0x11 } else { 0xEC });
        pad_toggle = !pad_toggle;
    }
    codewords
}

pub(super) fn interleave_qr_blocks(data_cw: &[u8], spec: QrEcSpec) -> Vec<bool> {
    let total_blocks = spec.g1_blocks + spec.g2_blocks;
    let mut data_blocks = Vec::with_capacity(total_blocks);
    let mut ec_blocks = Vec::with_capacity(total_blocks);
    let mut cursor = 0usize;
    for b_idx in 0..total_blocks {
        let len = if b_idx < spec.g1_blocks {
            spec.g1_data_cw
        } else {
            spec.g2_data_cw
        };
        let slice = &data_cw[cursor..cursor + len];
        cursor += len;
        data_blocks.push(slice);
        ec_blocks.push(rs_compute_ec(slice, spec.ec_cw_per_block));
    }

    let max_data_len = spec.g1_data_cw.max(spec.g2_data_cw);
    let total_cw = spec.total_data_cw() + total_blocks * spec.ec_cw_per_block;
    let mut out_bits = Vec::with_capacity(total_cw * 8 + qr_remainder_bits(spec.version));
    for col in 0..max_data_len {
        for block in &data_blocks {
            if let Some(&byte) = block.get(col) {
                push_bits(&mut out_bits, usize::from(byte), 8);
            }
        }
    }
    for col in 0..spec.ec_cw_per_block {
        for ec in &ec_blocks {
            push_bits(&mut out_bits, usize::from(ec[col]), 8);
        }
    }
    out_bits.resize(out_bits.len() + qr_remainder_bits(spec.version), false);
    out_bits
}

pub(super) fn set_fn_module(
    size: usize,
    modules: &mut [bool],
    is_function: &mut [bool],
    row: usize,
    col: usize,
    dark: bool,
) {
    let idx = row * size + col;
    modules[idx] = dark;
    is_function[idx] = true;
}

pub(super) fn draw_finder_with_separator(
    size: usize,
    modules: &mut [bool],
    is_function: &mut [bool],
    top: usize,
    left: usize,
) {
    let r_start = top.saturating_sub(1);
    let r_end = (top + 8).min(size);
    let c_start = left.saturating_sub(1);
    let c_end = (left + 8).min(size);
    for r in r_start..r_end {
        for c in c_start..c_end {
            let in_finder = r >= top && r < top + 7 && c >= left && c < left + 7;
            let dark = if in_finder {
                let dr = r - top;
                let dc = c - left;
                let border = dr == 0 || dr == 6 || dc == 0 || dc == 6;
                let center = (2..=4).contains(&dr) && (2..=4).contains(&dc);
                border || center
            } else {
                false
            };
            set_fn_module(size, modules, is_function, r, c, dark);
        }
    }
}

pub(super) fn draw_alignment_pattern(
    size: usize,
    modules: &mut [bool],
    is_function: &mut [bool],
    center_r: usize,
    center_c: usize,
) {
    for dr in -2isize..=2 {
        for dc in -2isize..=2 {
            let r = (center_r as isize + dr) as usize;
            let c = (center_c as isize + dc) as usize;
            let dist = dr.abs().max(dc.abs());
            set_fn_module(size, modules, is_function, r, c, dist != 1);
        }
    }
}

pub(super) fn bch_15_5_format(ec: QrErrorCorrection, mask: u8) -> u16 {
    let ec_bits: u16 = match ec {
        QrErrorCorrection::L => 1,
        QrErrorCorrection::M => 0,
        QrErrorCorrection::Q => 3,
        QrErrorCorrection::H => 2,
    };
    let data = (ec_bits << 3) | u16::from(mask & 7);
    let mut rem = data << 10;
    for shift in (0..=4).rev() {
        if (rem & (1 << (shift + 10))) != 0 {
            rem ^= 0x537 << shift;
        }
    }
    ((data << 10) | rem) ^ 0x5412
}

pub(super) fn bch_18_6_version(version: u8) -> u32 {
    let data = u32::from(version);
    let mut rem = data << 12;
    for shift in (0..=5).rev() {
        if (rem & (1 << (shift + 12))) != 0 {
            rem ^= 0x1F25 << shift;
        }
    }
    (data << 12) | rem
}

pub(super) fn draw_format_bits(
    size: usize,
    modules: &mut [bool],
    is_function: &mut [bool],
    ec: QrErrorCorrection,
    mask: u8,
) {
    let bits = bch_15_5_format(ec, mask);
    for i in 0..15 {
        let dark = ((bits >> (14 - i)) & 1) != 0;
        let (r1, c1) = match i {
            0..=5 => (8, i),
            6 => (8, 7),
            7 => (8, 8),
            8 => (7, 8),
            _ => (14 - i, 8),
        };
        set_fn_module(size, modules, is_function, r1, c1, dark);
        let (r2, c2) = if i < 7 {
            (size - 1 - i, 8)
        } else {
            (8, size - 15 + i)
        };
        set_fn_module(size, modules, is_function, r2, c2, dark);
    }
}

pub(super) fn draw_version_bits(
    size: usize,
    modules: &mut [bool],
    is_function: &mut [bool],
    version: u8,
) {
    if version < 7 {
        return;
    }
    let bits = bch_18_6_version(version);
    for i in 0..18 {
        let dark = ((bits >> i) & 1) != 0;
        let a = size - 11 + (i % 3);
        let b = i / 3;
        set_fn_module(size, modules, is_function, a, b, dark);
        set_fn_module(size, modules, is_function, b, a, dark);
    }
}

pub(super) fn place_qr_function_patterns(
    version: u8,
    ec: QrErrorCorrection,
) -> (usize, Vec<bool>, Vec<bool>) {
    let size = 17 + 4 * usize::from(version);
    let mut modules = vec![false; size * size];
    let mut is_function = vec![false; size * size];

    draw_finder_with_separator(size, &mut modules, &mut is_function, 0, 0);
    draw_finder_with_separator(size, &mut modules, &mut is_function, 0, size - 7);
    draw_finder_with_separator(size, &mut modules, &mut is_function, size - 7, 0);

    let centers = qr_alignment_centers(version);
    let last_idx = centers.len().saturating_sub(1);
    for (ri, &cr) in centers.iter().enumerate() {
        for (ci, &cc) in centers.iter().enumerate() {
            let corner =
                (ri == 0 && ci == 0) || (ri == 0 && ci == last_idx) || (ri == last_idx && ci == 0);
            if !corner {
                draw_alignment_pattern(size, &mut modules, &mut is_function, cr, cc);
            }
        }
    }

    for i in 8..(size - 8) {
        let dark = i % 2 == 0;
        set_fn_module(size, &mut modules, &mut is_function, 6, i, dark);
        set_fn_module(size, &mut modules, &mut is_function, i, 6, dark);
    }
    set_fn_module(size, &mut modules, &mut is_function, size - 8, 8, true);
    draw_format_bits(size, &mut modules, &mut is_function, ec, 0);
    draw_version_bits(size, &mut modules, &mut is_function, version);
    (size, modules, is_function)
}

#[inline]
pub(super) const fn mask_predicate(mask: u8, row: usize, col: usize) -> bool {
    match mask {
        0 => (row + col).is_multiple_of(2),
        1 => row.is_multiple_of(2),
        2 => col.is_multiple_of(3),
        3 => (row + col).is_multiple_of(3),
        4 => ((row / 2) + (col / 3)).is_multiple_of(2),
        5 => ((row * col) % 2) + ((row * col) % 3) == 0,
        6 => (((row * col) % 2) + ((row * col) % 3)).is_multiple_of(2),
        _ => (((row + col) % 2) + ((row * col) % 3)).is_multiple_of(2),
    }
}

pub(super) fn place_data_zigzag(
    size: usize,
    modules: &mut [bool],
    is_function: &[bool],
    bits: &[bool],
) {
    let mut bit_idx = 0usize;
    let mut right_col = size as isize - 1;
    let mut upward = true;
    while right_col >= 1 {
        if right_col == 6 {
            right_col -= 1;
        }
        for step in 0..size {
            let row = if upward { size - 1 - step } else { step };
            for offset in 0..2isize {
                let col = (right_col - offset) as usize;
                let idx = row * size + col;
                if !is_function[idx] {
                    modules[idx] = bits.get(bit_idx).copied().unwrap_or(false);
                    bit_idx += 1;
                }
            }
        }
        upward = !upward;
        right_col -= 2;
    }
}

pub(super) fn read_zigzag_bits(
    size: usize,
    modules: &[bool],
    is_function: &[bool],
    mask: u8,
) -> Vec<bool> {
    let mut out = Vec::new();
    let mut right_col = size as isize - 1;
    let mut upward = true;
    while right_col >= 1 {
        if right_col == 6 {
            right_col -= 1;
        }
        for step in 0..size {
            let row = if upward { size - 1 - step } else { step };
            for offset in 0..2isize {
                let col = (right_col - offset) as usize;
                let idx = row * size + col;
                if !is_function[idx] {
                    let bit = modules[idx] ^ mask_predicate(mask, row, col);
                    out.push(bit);
                }
            }
        }
        upward = !upward;
        right_col -= 2;
    }
    out
}

pub(super) fn qr_line_n1_n3_penalty(line: &[bool]) -> usize {
    let mut penalty = 0usize;
    let mut run_color = line[0];
    let mut run_len = 1usize;
    for &cell in &line[1..] {
        if cell == run_color {
            run_len += 1;
        } else {
            if run_len >= 5 {
                penalty += 3 + (run_len - 5);
            }
            run_color = cell;
            run_len = 1;
        }
    }
    if run_len >= 5 {
        penalty += 3 + (run_len - 5);
    }
    const PAT_A: [bool; 11] = [
        true, false, true, true, true, false, true, false, false, false, false,
    ];
    const PAT_B: [bool; 11] = [
        false, false, false, false, true, false, true, true, true, false, true,
    ];
    for win in line.windows(11) {
        if win == PAT_A || win == PAT_B {
            penalty += 40;
        }
    }
    penalty
}

pub(super) fn qr_penalty_score(size: usize, modules: &[bool]) -> usize {
    let mut penalty = 0usize;
    let mut col_buf = vec![false; size];
    for r in 0..size {
        penalty += qr_line_n1_n3_penalty(&modules[r * size..(r + 1) * size]);
    }
    for c in 0..size {
        for r in 0..size {
            col_buf[r] = modules[r * size + c];
        }
        penalty += qr_line_n1_n3_penalty(&col_buf);
    }
    for r in 0..(size - 1) {
        for c in 0..(size - 1) {
            let v = modules[r * size + c];
            if v == modules[r * size + c + 1]
                && v == modules[(r + 1) * size + c]
                && v == modules[(r + 1) * size + c + 1]
            {
                penalty += 3;
            }
        }
    }
    let dark = modules.iter().filter(|&&b| b).count();
    let total = size * size;
    let k = (dark * 2).abs_diff(total) * 10 / total;
    penalty + k * 10
}

/// Encodes `payload` bytes at `ec_level` into an ISO/IEC 18004 QR matrix (`Versions 1..=10`, Byte mode).
pub fn encode_qr_matrix(
    payload: &[u8],
    ec_level: QrErrorCorrection,
) -> Result<QrMatrix, StoreRejection> {
    let spec = select_qr_version(payload.len(), ec_level)?;
    let data_cw = encode_qr_data_codewords(payload, spec);
    let stream_bits = interleave_qr_blocks(&data_cw, spec);
    let (size, mut base_modules, mut is_function) =
        place_qr_function_patterns(spec.version, ec_level);
    place_data_zigzag(size, &mut base_modules, &is_function, &stream_bits);

    let mut best_mask = 0u8;
    let mut best_score = usize::MAX;
    let mut best_modules = Vec::new();
    let mut candidate = vec![false; size * size];

    for mask in 0u8..8 {
        candidate.copy_from_slice(&base_modules);
        for r in 0..size {
            for c in 0..size {
                let idx = r * size + c;
                if !is_function[idx] && mask_predicate(mask, r, c) {
                    candidate[idx] = !candidate[idx];
                }
            }
        }
        draw_format_bits(size, &mut candidate, &mut is_function, ec_level, mask);
        let score = qr_penalty_score(size, &candidate);
        if score < best_score {
            best_score = score;
            best_mask = mask;
            best_modules = candidate.clone();
        }
    }

    Ok(QrMatrix {
        version: spec.version,
        size,
        mask: best_mask,
        format_bits: bch_15_5_format(ec_level, best_mask),
        modules: best_modules,
        is_function,
        ec_level,
    })
}

pub(super) fn validate_code128_payload(payload: &str) -> Result<(), StoreRejection> {
    let bytes = payload.as_bytes();
    if bytes.is_empty() || bytes.len() > CODE128_MAX_CHARS {
        return Err(StoreRejection::InvalidArgs(format!(
            "Code 128 payload length {} must be in 1..={CODE128_MAX_CHARS}",
            bytes.len()
        )));
    }
    if !bytes.iter().all(|&b| (0x20..=0x7E).contains(&b)) {
        return Err(StoreRejection::InvalidArgs(
            "Code 128 Set B requires printable ASCII characters (0x20..=0x7E)".to_owned(),
        ));
    }
    Ok(())
}

/// Computes Code 128 Set B Modulo-103 checksum and symbol index list `[104, ..., check, 106]`.
pub fn code128_checksum_and_patterns(payload: &str) -> Result<(u8, Vec<u8>), StoreRejection> {
    validate_code128_payload(payload)?;
    let bytes = payload.as_bytes();
    let mut sum: u32 = 104;
    let mut syms = Vec::with_capacity(bytes.len() + 3);
    syms.push(104);
    for (idx, &b) in bytes.iter().enumerate() {
        let code = b - 0x20;
        sum += u32::try_from(idx + 1).unwrap_or(0) * u32::from(code);
        syms.push(code);
    }
    let check = (sum % 103) as u8;
    syms.push(check);
    syms.push(106);
    Ok((check, syms))
}

pub(super) fn encode_code128_bars(
    payload: &str,
) -> Result<(usize, Vec<(usize, usize)>), StoreRejection> {
    let (_, syms) = code128_checksum_and_patterns(payload)?;
    let quiet = 10usize;
    let mut x = quiet;
    let mut bars = Vec::new();
    for sym in syms {
        if sym == 106 {
            for (i, &w) in CODE128_STOP_PATTERN.iter().enumerate() {
                let wu = usize::from(w);
                if i % 2 == 0 {
                    bars.push((x, wu));
                }
                x += wu;
            }
        } else {
            let pat = CODE128_PATTERNS[usize::from(sym)];
            for (i, &w) in pat.iter().enumerate() {
                let wu = usize::from(w);
                if i % 2 == 0 {
                    bars.push((x, wu));
                }
                x += wu;
            }
        }
    }
    Ok((x + quiet, bars))
}

pub(super) fn compute_ean13_digits(payload: &str) -> Result<[u8; 13], StoreRejection> {
    let bytes = payload.as_bytes();
    if !matches!(bytes.len(), 12 | 13) || !bytes.iter().all(u8::is_ascii_digit) {
        return Err(StoreRejection::InvalidArgs(
            "EAN-13 payload must be 12 or 13 ASCII digits".to_owned(),
        ));
    }
    let mut digits = [0u8; 13];
    for i in 0..12 {
        digits[i] = bytes[i] - b'0';
    }
    let weighted_sum: u32 = digits[..12]
        .iter()
        .enumerate()
        .map(|(i, &d)| u32::from(d) * if i % 2 == 0 { 1 } else { 3 })
        .sum();
    let expected_check = ((10 - (weighted_sum % 10)) % 10) as u8;
    if bytes.len() == 13 {
        let provided = bytes[12] - b'0';
        if provided != expected_check {
            return Err(StoreRejection::InvalidArgs(format!(
                "EAN-13 check digit mismatch: expected {expected_check}, got {provided}"
            )));
        }
    }
    digits[12] = expected_check;
    Ok(digits)
}

#[inline]
pub(super) const fn reverse_7bits(v: u8) -> u8 {
    let mut out = 0u8;
    let mut i = 0u8;
    while i < 7 {
        if (v >> i) & 1 != 0 {
            out |= 1 << (6 - i);
        }
        i += 1;
    }
    out
}

pub(super) fn push_ean_bits(
    bits_7: u8,
    x: &mut usize,
    is_guard: bool,
    bars: &mut Vec<(usize, usize, bool)>,
) {
    for shift in (0..7).rev() {
        if ((bits_7 >> shift) & 1) != 0 {
            bars.push((*x, 1, is_guard));
        }
        *x += 1;
    }
}
