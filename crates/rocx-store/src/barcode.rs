//! Pure-Rust offline vector barcode and QR Code engine (`QR Code`, `Code 128`, `EAN-13`, `Code 39`).

use std::fmt::Write as _;
use std::sync::Arc;

use rocx_contracts::{BarcodeSymbology, QrErrorCorrection};
use serde::{Deserialize, Serialize};

use crate::errors::StoreRejection;
use crate::namespaces::{PrefixTag, ROCX_BARCODE_EXT_URI, ROCX_EXT_NS, XmlNamespace};
use crate::tree::{
    ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode,
};
use crate::xml::NamespaceBinding;
use crate::xml_util::{is_valid_xml_text, parse_i64_bytes};

/// Default barcode width in EMUs (`2.0 in`).
pub const DEFAULT_BARCODE_WIDTH_EMU: i64 = 1_828_800;
/// Default barcode height in EMUs (`2.0 in`).
pub const DEFAULT_BARCODE_HEIGHT_EMU: i64 = 1_828_800;
/// Default linear (1D) barcode width in EMUs (`3.0 in`).
pub const DEFAULT_LINEAR_BARCODE_WIDTH_EMU: i64 = 2_743_200;
/// Default linear (1D) barcode height in EMUs (`1.0 in`).
pub const DEFAULT_LINEAR_BARCODE_HEIGHT_EMU: i64 = 914_400;

const ST_POSITIVE_COORDINATE_MAX: i64 = 27_273_042_316_900;
const EMU_PER_INCH: f64 = 914_400.0;
const SVG_DPI: f64 = 96.0;
const MAX_SVG_PX: f64 = 2000.0;
const QR_MAX_PAYLOAD_BYTES: usize = 256;
const CODE128_MAX_CHARS: usize = 80;
const CODE39_MAX_CHARS: usize = 64;

/// Complete lossless specification of an embedded vector barcode / QR Code drawing.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct BarcodeSpec {
    /// Barcode or 2D matrix symbology.
    pub symbology: BarcodeSymbology,
    /// Encoded payload text.
    pub payload: String,
    /// Reed-Solomon error correction level (used when `symbology == BarcodeSymbology::QrCode`).
    pub ec_level: QrErrorCorrection,
    /// Foreground module/bar RGB hex color (`6` uppercase hex digits, optional leading `#` accepted on input).
    pub fg_hex: String,
    /// Optional background RGB hex color (`None` = transparent background).
    pub bg_hex: Option<String>,
    /// Whether to render human-readable text below the code.
    pub show_human_text: bool,
    /// Drawing extent width in EMUs (`1..=27_273_042_316_900`).
    pub width_emu: i64,
    /// Drawing extent height in EMUs (`1..=27_273_042_316_900`).
    pub height_emu: i64,
}

impl Default for BarcodeSpec {
    fn default() -> Self {
        Self {
            symbology: BarcodeSymbology::QrCode,
            payload: "https://github.com/Hefaistos68/rocx".to_owned(),
            ec_level: QrErrorCorrection::M,
            fg_hex: "000000".to_owned(),
            bg_hex: Some("FFFFFF".to_owned()),
            show_human_text: true,
            width_emu: DEFAULT_BARCODE_WIDTH_EMU,
            height_emu: DEFAULT_BARCODE_HEIGHT_EMU,
        }
    }
}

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

impl BarcodeSpec {
    /// Validates symbology payload constraints, colors, XML safety, and EMU dimensions.
    pub fn validate(&self) -> Result<(), StoreRejection> {
        if !(1..=ST_POSITIVE_COORDINATE_MAX).contains(&self.width_emu)
            || !(1..=ST_POSITIVE_COORDINATE_MAX).contains(&self.height_emu)
        {
            return Err(StoreRejection::InvalidArgs(format!(
                "barcode extent ({}x{}) must be in 1..={ST_POSITIVE_COORDINATE_MAX}",
                self.width_emu, self.height_emu
            )));
        }
        let _ = normalize_hex_rgb(&self.fg_hex)?;
        if let Some(bg) = &self.bg_hex {
            let _ = normalize_hex_rgb(bg)?;
        }
        if !is_valid_xml_text(&self.payload) {
            return Err(StoreRejection::InvalidArgs(
                "barcode payload contains invalid XML 1.0 characters".to_owned(),
            ));
        }
        match self.symbology {
            BarcodeSymbology::QrCode => {
                let bytes = self.payload.as_bytes();
                if bytes.is_empty() || bytes.len() > QR_MAX_PAYLOAD_BYTES {
                    return Err(StoreRejection::InvalidArgs(format!(
                        "QR payload byte length {} must be in 1..={QR_MAX_PAYLOAD_BYTES}",
                        bytes.len()
                    )));
                }
                let _ = select_qr_version(bytes.len(), self.ec_level)?;
            }
            BarcodeSymbology::Code128 => {
                validate_code128_payload(&self.payload)?;
            }
            BarcodeSymbology::Ean13 => {
                let _ = compute_ean13_digits(&self.payload)?;
            }
            BarcodeSymbology::Code39 => {
                validate_code39_payload(&self.payload)?;
            }
        }
        Ok(())
    }

    pub(crate) fn normalized(&self) -> Result<Self, StoreRejection> {
        self.validate()?;
        let fg_hex = normalize_hex_rgb(&self.fg_hex)?;
        let bg_hex = self.bg_hex.as_deref().map(normalize_hex_rgb).transpose()?;
        Ok(Self {
            symbology: self.symbology,
            payload: self.payload.clone(),
            ec_level: self.ec_level,
            fg_hex,
            bg_hex,
            show_human_text: self.show_human_text,
            width_emu: self.width_emu,
            height_emu: self.height_emu,
        })
    }
}

// ---------------------------------------------------------------------------
// QR Code (ISO/IEC 18004, Byte mode, Versions 1..=10, EC L/M/Q/H)
// ---------------------------------------------------------------------------

/// Encoded ISO/IEC 18004 QR matrix (`size x size` modules, row-major).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrMatrix {
    /// QR version (`1..=10`).
    pub version: u8,
    /// Matrix side dimension (`17 + 4 * version`, `21..=57`).
    pub size: usize,
    /// Chosen mask pattern (`0..=7`).
    pub mask: u8,
    /// Masked BCH(15, 5) format word (`15` bits, bit 14 MSB .. bit 0 LSB).
    pub format_bits: u16,
    /// Row-major module grid (`true` = dark module).
    pub modules: Vec<bool>,
    is_function: Vec<bool>,
    ec_level: QrErrorCorrection,
}

impl QrMatrix {
    /// Returns the dark/light state of module `(row, col)`.
    #[must_use]
    pub fn module(&self, row: usize, col: usize) -> bool {
        self.modules
            .get(row * self.size + col)
            .copied()
            .unwrap_or(false)
    }

    /// Unmasks and extracts the raw interleaved data + EC codewords from the matrix.
    #[must_use]
    pub fn decode_unmasked_codewords(&self) -> Vec<u8> {
        let bits = read_zigzag_bits(self.size, &self.modules, &self.is_function, self.mask);
        let cw_count = bits.len() / 8;
        let mut out = Vec::with_capacity(cw_count);
        for chunk in bits[..cw_count * 8].as_chunks::<8>().0 {
            let mut byte = 0u8;
            for &b in chunk {
                byte = (byte << 1) | u8::from(b);
            }
            out.push(byte);
        }
        out
    }
}

#[derive(Clone, Copy)]
struct QrEcSpec {
    version: u8,
    ec_cw_per_block: usize,
    g1_blocks: usize,
    g1_data_cw: usize,
    g2_blocks: usize,
    g2_data_cw: usize,
}

impl QrEcSpec {
    const fn total_data_cw(self) -> usize {
        self.g1_blocks * self.g1_data_cw + self.g2_blocks * self.g2_data_cw
    }
}

const QR_EC_SPECS: [[QrEcSpec; 4]; 10] = [
    // V1 (26)
    [
        QrEcSpec {
            version: 1,
            ec_cw_per_block: 7,
            g1_blocks: 1,
            g1_data_cw: 19,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 1,
            ec_cw_per_block: 10,
            g1_blocks: 1,
            g1_data_cw: 16,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 1,
            ec_cw_per_block: 13,
            g1_blocks: 1,
            g1_data_cw: 13,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 1,
            ec_cw_per_block: 17,
            g1_blocks: 1,
            g1_data_cw: 9,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
    ],
    // V2 (44)
    [
        QrEcSpec {
            version: 2,
            ec_cw_per_block: 10,
            g1_blocks: 1,
            g1_data_cw: 34,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 2,
            ec_cw_per_block: 16,
            g1_blocks: 1,
            g1_data_cw: 28,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 2,
            ec_cw_per_block: 22,
            g1_blocks: 1,
            g1_data_cw: 22,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 2,
            ec_cw_per_block: 28,
            g1_blocks: 1,
            g1_data_cw: 16,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
    ],
    // V3 (70)
    [
        QrEcSpec {
            version: 3,
            ec_cw_per_block: 15,
            g1_blocks: 1,
            g1_data_cw: 55,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 3,
            ec_cw_per_block: 26,
            g1_blocks: 1,
            g1_data_cw: 44,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 3,
            ec_cw_per_block: 18,
            g1_blocks: 2,
            g1_data_cw: 17,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 3,
            ec_cw_per_block: 22,
            g1_blocks: 2,
            g1_data_cw: 13,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
    ],
    // V4 (100)
    [
        QrEcSpec {
            version: 4,
            ec_cw_per_block: 20,
            g1_blocks: 1,
            g1_data_cw: 80,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 4,
            ec_cw_per_block: 18,
            g1_blocks: 2,
            g1_data_cw: 32,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 4,
            ec_cw_per_block: 26,
            g1_blocks: 2,
            g1_data_cw: 24,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 4,
            ec_cw_per_block: 16,
            g1_blocks: 4,
            g1_data_cw: 9,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
    ],
    // V5 (134)
    [
        QrEcSpec {
            version: 5,
            ec_cw_per_block: 26,
            g1_blocks: 1,
            g1_data_cw: 108,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 5,
            ec_cw_per_block: 24,
            g1_blocks: 2,
            g1_data_cw: 43,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 5,
            ec_cw_per_block: 18,
            g1_blocks: 2,
            g1_data_cw: 15,
            g2_blocks: 2,
            g2_data_cw: 16,
        },
        QrEcSpec {
            version: 5,
            ec_cw_per_block: 22,
            g1_blocks: 2,
            g1_data_cw: 11,
            g2_blocks: 2,
            g2_data_cw: 12,
        },
    ],
    // V6 (172)
    [
        QrEcSpec {
            version: 6,
            ec_cw_per_block: 18,
            g1_blocks: 2,
            g1_data_cw: 68,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 6,
            ec_cw_per_block: 16,
            g1_blocks: 4,
            g1_data_cw: 27,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 6,
            ec_cw_per_block: 24,
            g1_blocks: 4,
            g1_data_cw: 19,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 6,
            ec_cw_per_block: 28,
            g1_blocks: 4,
            g1_data_cw: 15,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
    ],
    // V7 (196)
    [
        QrEcSpec {
            version: 7,
            ec_cw_per_block: 20,
            g1_blocks: 2,
            g1_data_cw: 78,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 7,
            ec_cw_per_block: 18,
            g1_blocks: 4,
            g1_data_cw: 31,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 7,
            ec_cw_per_block: 18,
            g1_blocks: 2,
            g1_data_cw: 14,
            g2_blocks: 4,
            g2_data_cw: 15,
        },
        QrEcSpec {
            version: 7,
            ec_cw_per_block: 26,
            g1_blocks: 4,
            g1_data_cw: 13,
            g2_blocks: 1,
            g2_data_cw: 14,
        },
    ],
    // V8 (242)
    [
        QrEcSpec {
            version: 8,
            ec_cw_per_block: 24,
            g1_blocks: 2,
            g1_data_cw: 97,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 8,
            ec_cw_per_block: 22,
            g1_blocks: 2,
            g1_data_cw: 38,
            g2_blocks: 2,
            g2_data_cw: 39,
        },
        QrEcSpec {
            version: 8,
            ec_cw_per_block: 22,
            g1_blocks: 4,
            g1_data_cw: 18,
            g2_blocks: 2,
            g2_data_cw: 19,
        },
        QrEcSpec {
            version: 8,
            ec_cw_per_block: 26,
            g1_blocks: 4,
            g1_data_cw: 14,
            g2_blocks: 2,
            g2_data_cw: 15,
        },
    ],
    // V9 (292)
    [
        QrEcSpec {
            version: 9,
            ec_cw_per_block: 30,
            g1_blocks: 2,
            g1_data_cw: 116,
            g2_blocks: 0,
            g2_data_cw: 0,
        },
        QrEcSpec {
            version: 9,
            ec_cw_per_block: 22,
            g1_blocks: 3,
            g1_data_cw: 36,
            g2_blocks: 2,
            g2_data_cw: 37,
        },
        QrEcSpec {
            version: 9,
            ec_cw_per_block: 20,
            g1_blocks: 4,
            g1_data_cw: 16,
            g2_blocks: 4,
            g2_data_cw: 17,
        },
        QrEcSpec {
            version: 9,
            ec_cw_per_block: 24,
            g1_blocks: 4,
            g1_data_cw: 12,
            g2_blocks: 4,
            g2_data_cw: 13,
        },
    ],
    // V10 (346)
    [
        QrEcSpec {
            version: 10,
            ec_cw_per_block: 18,
            g1_blocks: 2,
            g1_data_cw: 68,
            g2_blocks: 2,
            g2_data_cw: 69,
        },
        QrEcSpec {
            version: 10,
            ec_cw_per_block: 26,
            g1_blocks: 4,
            g1_data_cw: 43,
            g2_blocks: 1,
            g2_data_cw: 44,
        },
        QrEcSpec {
            version: 10,
            ec_cw_per_block: 24,
            g1_blocks: 6,
            g1_data_cw: 19,
            g2_blocks: 2,
            g2_data_cw: 20,
        },
        QrEcSpec {
            version: 10,
            ec_cw_per_block: 28,
            g1_blocks: 6,
            g1_data_cw: 15,
            g2_blocks: 2,
            g2_data_cw: 16,
        },
    ],
];

const fn ec_index(ec: QrErrorCorrection) -> usize {
    match ec {
        QrErrorCorrection::L => 0,
        QrErrorCorrection::M => 1,
        QrErrorCorrection::Q => 2,
        QrErrorCorrection::H => 3,
    }
}

const fn qr_count_bits(version: u8) -> usize {
    if version <= 9 { 8 } else { 16 }
}

const fn qr_remainder_bits(version: u8) -> usize {
    match version {
        2..=6 => 7,
        _ => 0,
    }
}

const fn qr_alignment_centers(version: u8) -> &'static [usize] {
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

fn select_qr_version(byte_len: usize, ec: QrErrorCorrection) -> Result<QrEcSpec, StoreRejection> {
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

struct Gf256 {
    exp: [u8; 512],
    log: [u8; 256],
}

const fn build_gf256() -> Gf256 {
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

const GF256: Gf256 = build_gf256();

#[inline]
const fn gf_mul(a: u8, b: u8) -> u8 {
    if a == 0 || b == 0 {
        return 0;
    }
    let idx = (GF256.log[a as usize] as usize) + (GF256.log[b as usize] as usize);
    GF256.exp[idx]
}

fn rs_generator_poly(degree: usize) -> Vec<u8> {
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

fn rs_compute_ec(data: &[u8], ec_len: usize) -> Vec<u8> {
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

fn push_bits(bits: &mut Vec<bool>, value: usize, count: usize) {
    for shift in (0..count).rev() {
        bits.push(((value >> shift) & 1) != 0);
    }
}

fn encode_qr_data_codewords(payload: &[u8], spec: QrEcSpec) -> Vec<u8> {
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

fn interleave_qr_blocks(data_cw: &[u8], spec: QrEcSpec) -> Vec<bool> {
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

fn set_fn_module(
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

fn draw_finder_with_separator(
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

fn draw_alignment_pattern(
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

fn bch_15_5_format(ec: QrErrorCorrection, mask: u8) -> u16 {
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

fn bch_18_6_version(version: u8) -> u32 {
    let data = u32::from(version);
    let mut rem = data << 12;
    for shift in (0..=5).rev() {
        if (rem & (1 << (shift + 12))) != 0 {
            rem ^= 0x1F25 << shift;
        }
    }
    (data << 12) | rem
}

fn draw_format_bits(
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

fn draw_version_bits(size: usize, modules: &mut [bool], is_function: &mut [bool], version: u8) {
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

fn place_qr_function_patterns(version: u8, ec: QrErrorCorrection) -> (usize, Vec<bool>, Vec<bool>) {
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
const fn mask_predicate(mask: u8, row: usize, col: usize) -> bool {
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

fn place_data_zigzag(size: usize, modules: &mut [bool], is_function: &[bool], bits: &[bool]) {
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

fn read_zigzag_bits(size: usize, modules: &[bool], is_function: &[bool], mask: u8) -> Vec<bool> {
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

fn qr_line_n1_n3_penalty(line: &[bool]) -> usize {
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

fn qr_penalty_score(size: usize, modules: &[bool]) -> usize {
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

// ---------------------------------------------------------------------------
// Code 128 (Code Set B, Start 104, Mod-103 checksum, Stop 106)
// ---------------------------------------------------------------------------

const CODE128_PATTERNS: [[u8; 6]; 106] = [
    [2, 1, 2, 2, 2, 2],
    [2, 2, 2, 1, 2, 2],
    [2, 2, 2, 2, 2, 1],
    [1, 2, 1, 2, 2, 3],
    [1, 2, 1, 3, 2, 2],
    [1, 3, 1, 2, 2, 2],
    [1, 2, 2, 2, 1, 3],
    [1, 2, 2, 3, 1, 2],
    [1, 3, 2, 2, 1, 2],
    [2, 2, 1, 2, 1, 3],
    [2, 2, 1, 3, 1, 2],
    [2, 3, 1, 2, 1, 2],
    [1, 1, 2, 2, 3, 2],
    [1, 2, 2, 1, 3, 2],
    [1, 2, 2, 2, 3, 1],
    [1, 1, 3, 2, 2, 2],
    [1, 2, 3, 1, 2, 2],
    [1, 2, 3, 2, 2, 1],
    [2, 2, 3, 2, 1, 1],
    [2, 2, 1, 1, 3, 2],
    [2, 2, 1, 2, 3, 1],
    [2, 1, 3, 2, 1, 2],
    [2, 2, 3, 1, 1, 2],
    [3, 1, 2, 1, 3, 1],
    [3, 1, 1, 2, 2, 2],
    [3, 2, 1, 1, 2, 2],
    [3, 2, 1, 2, 2, 1],
    [3, 1, 2, 2, 1, 2],
    [3, 2, 2, 1, 1, 2],
    [3, 2, 2, 2, 1, 1],
    [2, 1, 2, 1, 2, 3],
    [2, 1, 2, 3, 2, 1],
    [2, 3, 2, 1, 2, 1],
    [1, 1, 1, 3, 2, 3],
    [1, 3, 1, 1, 2, 3],
    [1, 3, 1, 3, 2, 1],
    [1, 1, 2, 3, 1, 3],
    [1, 3, 2, 1, 1, 3],
    [1, 3, 2, 3, 1, 1],
    [2, 1, 1, 3, 1, 3],
    [2, 3, 1, 1, 1, 3],
    [2, 3, 1, 3, 1, 1],
    [1, 1, 2, 1, 3, 3],
    [1, 1, 2, 3, 3, 1],
    [1, 3, 2, 1, 3, 1],
    [1, 1, 3, 1, 2, 3],
    [1, 1, 3, 3, 2, 1],
    [1, 3, 3, 1, 2, 1],
    [3, 1, 3, 1, 2, 1],
    [2, 1, 1, 3, 3, 1],
    [2, 3, 1, 1, 3, 1],
    [2, 1, 3, 1, 1, 3],
    [2, 1, 3, 3, 1, 1],
    [2, 1, 3, 1, 3, 1],
    [3, 1, 1, 1, 2, 3],
    [3, 1, 1, 3, 2, 1],
    [3, 3, 1, 1, 2, 1],
    [3, 1, 2, 1, 1, 3],
    [3, 1, 2, 3, 1, 1],
    [3, 3, 2, 1, 1, 1],
    [3, 1, 4, 1, 1, 1],
    [2, 2, 1, 4, 1, 1],
    [4, 3, 1, 1, 1, 1],
    [1, 1, 1, 2, 2, 4],
    [1, 1, 1, 4, 2, 2],
    [1, 2, 1, 1, 2, 4],
    [1, 2, 1, 4, 2, 1],
    [1, 4, 1, 1, 2, 2],
    [1, 4, 1, 2, 2, 1],
    [1, 1, 2, 2, 1, 4],
    [1, 1, 2, 4, 1, 2],
    [1, 2, 2, 1, 1, 4],
    [1, 2, 2, 4, 1, 1],
    [1, 4, 2, 1, 1, 2],
    [1, 4, 2, 2, 1, 1],
    [2, 4, 1, 2, 1, 1],
    [2, 2, 1, 1, 1, 4],
    [4, 1, 3, 1, 1, 1],
    [2, 4, 1, 1, 1, 2],
    [1, 3, 4, 1, 1, 1],
    [1, 1, 1, 2, 4, 2],
    [1, 2, 1, 1, 4, 2],
    [1, 2, 1, 2, 4, 1],
    [1, 1, 4, 2, 1, 2],
    [1, 2, 4, 1, 1, 2],
    [1, 2, 4, 2, 1, 1],
    [4, 1, 1, 2, 1, 2],
    [4, 2, 1, 1, 1, 2],
    [4, 2, 1, 2, 1, 1],
    [2, 1, 2, 1, 4, 1],
    [2, 1, 4, 1, 2, 1],
    [4, 1, 2, 1, 2, 1],
    [1, 1, 1, 1, 4, 3],
    [1, 1, 1, 3, 4, 1],
    [1, 3, 1, 1, 4, 1],
    [1, 1, 4, 1, 1, 3],
    [1, 1, 4, 3, 1, 1],
    [4, 1, 1, 1, 1, 3],
    [4, 1, 1, 3, 1, 1],
    [1, 1, 3, 1, 4, 1],
    [1, 1, 4, 1, 3, 1],
    [3, 1, 1, 1, 4, 1],
    [4, 1, 1, 1, 3, 1],
    [2, 1, 1, 4, 1, 2],
    [2, 1, 1, 2, 1, 4],
    [2, 1, 1, 2, 3, 2],
];

const CODE128_STOP_PATTERN: [u8; 7] = [2, 3, 3, 1, 1, 1, 2];

fn validate_code128_payload(payload: &str) -> Result<(), StoreRejection> {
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

fn encode_code128_bars(payload: &str) -> Result<(usize, Vec<(usize, usize)>), StoreRejection> {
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

// ---------------------------------------------------------------------------
// EAN-13 (12 or 13 digits, Modulo-10 check digit, L/G/R parity tables)
// ---------------------------------------------------------------------------

const EAN13_L_PATTERNS: [u8; 10] = [
    0b000_1101, 0b001_1001, 0b001_0011, 0b011_1101, 0b010_0011, 0b011_0001, 0b010_1111, 0b011_1011,
    0b011_0111, 0b000_1011,
];

// First digit selects L (0) vs G (1) parity across digits 1..=6.
const EAN13_PARITY_TABLE: [[bool; 6]; 10] = [
    [false, false, false, false, false, false], // 0: LLLLLL
    [false, false, true, false, true, true],    // 1: LLGLGG
    [false, false, true, true, false, true],    // 2: LLGGLG
    [false, false, true, true, true, false],    // 3: LLGGGL
    [false, true, false, false, true, true],    // 4: LGLLGG
    [false, true, true, false, false, true],    // 5: LGGLLG
    [false, true, true, true, false, false],    // 6: LGGGLL
    [false, true, false, true, false, true],    // 7: LGLGLG
    [false, true, false, true, true, false],    // 8: LGLGGL
    [false, true, true, false, true, false],    // 9: LGGLGL
];

fn compute_ean13_digits(payload: &str) -> Result<[u8; 13], StoreRejection> {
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
const fn reverse_7bits(v: u8) -> u8 {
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

fn push_ean_bits(bits_7: u8, x: &mut usize, is_guard: bool, bars: &mut Vec<(usize, usize, bool)>) {
    for shift in (0..7).rev() {
        if ((bits_7 >> shift) & 1) != 0 {
            bars.push((*x, 1, is_guard));
        }
        *x += 1;
    }
}

fn merge_unit_bars(raw: Vec<(usize, usize, bool)>) -> Vec<(usize, usize, bool)> {
    let mut out: Vec<(usize, usize, bool)> = Vec::with_capacity(raw.len());
    for (x, w, guard) in raw {
        if let Some(last) = out.last_mut()
            && last.2 == guard
            && last.0 + last.1 == x
        {
            last.1 += w;
        } else {
            out.push((x, w, guard));
        }
    }
    out
}

struct Ean13Encoded {
    total_w: usize,
    bars: Vec<(usize, usize, bool)>,
    digits: [u8; 13],
}

fn encode_ean13_bars(payload: &str) -> Result<Ean13Encoded, StoreRejection> {
    let digits = compute_ean13_digits(payload)?;
    let parity = EAN13_PARITY_TABLE[usize::from(digits[0])];
    let left_quiet = 11usize;
    let right_quiet = 7usize;
    let mut x = left_quiet;
    let mut raw = Vec::new();

    // Left guard: 101
    raw.push((x, 1, true));
    raw.push((x + 2, 1, true));
    x += 3;

    for i in 0..6 {
        let l_pat = EAN13_L_PATTERNS[usize::from(digits[i + 1])];
        let pat = if parity[i] {
            reverse_7bits(!l_pat & 0x7F)
        } else {
            l_pat
        };
        push_ean_bits(pat, &mut x, false, &mut raw);
    }

    // Center guard: 01010
    raw.push((x + 1, 1, true));
    raw.push((x + 3, 1, true));
    x += 5;

    for &d in &digits[7..13] {
        let r_pat = !EAN13_L_PATTERNS[usize::from(d)] & 0x7F;
        push_ean_bits(r_pat, &mut x, false, &mut raw);
    }

    // Right guard: 101
    raw.push((x, 1, true));
    raw.push((x + 2, 1, true));
    x += 3;

    Ok(Ean13Encoded {
        total_w: x + right_quiet,
        bars: merge_unit_bars(raw),
        digits,
    })
}

// ---------------------------------------------------------------------------
// Code 39 ([0-9A-Z\-. $/+%], * start/stop)
// ---------------------------------------------------------------------------

fn code39_pattern_mask(ch: u8) -> Option<u16> {
    match ch {
        b'0' => Some(0b000110100),
        b'1' => Some(0b100100001),
        b'2' => Some(0b001100001),
        b'3' => Some(0b101100000),
        b'4' => Some(0b000110001),
        b'5' => Some(0b100110000),
        b'6' => Some(0b001110000),
        b'7' => Some(0b000100101),
        b'8' => Some(0b100100100),
        b'9' => Some(0b001100100),
        b'A' => Some(0b100001001),
        b'B' => Some(0b001001001),
        b'C' => Some(0b101001000),
        b'D' => Some(0b000011001),
        b'E' => Some(0b100011000),
        b'F' => Some(0b001011000),
        b'G' => Some(0b000001101),
        b'H' => Some(0b100001100),
        b'I' => Some(0b001001100),
        b'J' => Some(0b000011100),
        b'K' => Some(0b100000011),
        b'L' => Some(0b001000011),
        b'M' => Some(0b101000010),
        b'N' => Some(0b000010011),
        b'O' => Some(0b100010010),
        b'P' => Some(0b001010010),
        b'Q' => Some(0b000000111),
        b'R' => Some(0b100000110),
        b'S' => Some(0b001000110),
        b'T' => Some(0b000010110),
        b'U' => Some(0b110000001),
        b'V' => Some(0b011000001),
        b'W' => Some(0b111000000),
        b'X' => Some(0b010010001),
        b'Y' => Some(0b110010000),
        b'Z' => Some(0b011010000),
        b'-' => Some(0b010000101),
        b'.' => Some(0b110000100),
        b' ' => Some(0b011000100),
        b'*' => Some(0b010010100),
        b'$' => Some(0b010101000),
        b'/' => Some(0b010100010),
        b'+' => Some(0b010001010),
        b'%' => Some(0b000101010),
        _ => None,
    }
}

fn validate_code39_payload(payload: &str) -> Result<(), StoreRejection> {
    let bytes = payload.as_bytes();
    if bytes.is_empty() || bytes.len() > CODE39_MAX_CHARS {
        return Err(StoreRejection::InvalidArgs(format!(
            "Code 39 payload length {} must be in 1..={CODE39_MAX_CHARS}",
            bytes.len()
        )));
    }
    for &b in bytes {
        if b == b'*' || code39_pattern_mask(b).is_none() {
            return Err(StoreRejection::InvalidArgs(
                "Code 39 allows only [0-9A-Z\\-. $/+%]".to_owned(),
            ));
        }
    }
    Ok(())
}

fn encode_code39_bars(payload: &str) -> Result<(usize, Vec<(usize, usize)>), StoreRejection> {
    validate_code39_payload(payload)?;
    let quiet = 10usize;
    let mut x = quiet;
    let mut bars = Vec::new();
    let seq = std::iter::once(b'*')
        .chain(payload.as_bytes().iter().copied())
        .chain(std::iter::once(b'*'));
    for (idx, ch) in seq.enumerate() {
        if idx > 0 {
            x += 1; // Narrow inter-character gap.
        }
        let mask = code39_pattern_mask(ch)
            .ok_or_else(|| StoreRejection::InvalidArgs("invalid Code 39 character".to_owned()))?;
        for elem_idx in 0..9 {
            let wide = ((mask >> (8 - elem_idx)) & 1) != 0;
            let w = if wide { 3 } else { 1 };
            if elem_idx % 2 == 0 {
                bars.push((x, w));
            }
            x += w;
        }
    }
    Ok((x + quiet, bars))
}

// ---------------------------------------------------------------------------
// Offline 5x7 Geometric Vector Glyph Font (fontdb-free, deterministic in usvg)
// ---------------------------------------------------------------------------

// Each glyph is 7 rows of 5 bits (bit 4 = leftmost pixel, bit 0 = rightmost pixel).
const GLYPH_5X7_SPACE_TO_TILDE: [[u8; 7]; 95] = [
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00], // ' '
    [0x04, 0x04, 0x04, 0x04, 0x04, 0x00, 0x04], // '!'
    [0x0A, 0x0A, 0x00, 0x00, 0x00, 0x00, 0x00], // '"'
    [0x0A, 0x0A, 0x1F, 0x0A, 0x1F, 0x0A, 0x0A], // '#'
    [0x04, 0x0F, 0x14, 0x0E, 0x05, 0x1E, 0x04], // '$'
    [0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03], // '%'
    [0x0C, 0x12, 0x14, 0x08, 0x15, 0x12, 0x0D], // '&'
    [0x06, 0x04, 0x08, 0x00, 0x00, 0x00, 0x00], // '\''
    [0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02], // '('
    [0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08], // ')'
    [0x00, 0x04, 0x15, 0x0E, 0x15, 0x04, 0x00], // '*'
    [0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00], // '+'
    [0x00, 0x00, 0x00, 0x00, 0x06, 0x04, 0x08], // ','
    [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00], // '-'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06], // '.'
    [0x01, 0x01, 0x02, 0x04, 0x08, 0x10, 0x10], // '/'
    [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E], // '0'
    [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E], // '1'
    [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F], // '2'
    [0x1F, 0x02, 0x04, 0x06, 0x01, 0x11, 0x0E], // '3'
    [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02], // '4'
    [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E], // '5'
    [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E], // '6'
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08], // '7'
    [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E], // '8'
    [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C], // '9'
    [0x00, 0x06, 0x06, 0x00, 0x06, 0x06, 0x00], // ':'
    [0x00, 0x06, 0x06, 0x00, 0x06, 0x04, 0x08], // ';'
    [0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02], // '<'
    [0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00], // '='
    [0x08, 0x04, 0x02, 0x01, 0x02, 0x04, 0x08], // '>'
    [0x0E, 0x11, 0x01, 0x06, 0x04, 0x00, 0x04], // '?'
    [0x0E, 0x11, 0x17, 0x15, 0x17, 0x10, 0x0E], // '@'
    [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11], // 'A'
    [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E], // 'B'
    [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E], // 'C'
    [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E], // 'D'
    [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F], // 'E'
    [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10], // 'F'
    [0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F], // 'G'
    [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11], // 'H'
    [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E], // 'I'
    [0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C], // 'J'
    [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11], // 'K'
    [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F], // 'L'
    [0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11], // 'M'
    [0x11, 0x11, 0x19, 0x15, 0x13, 0x11, 0x11], // 'N'
    [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E], // 'O'
    [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10], // 'P'
    [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D], // 'Q'
    [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11], // 'R'
    [0x0E, 0x11, 0x10, 0x0E, 0x01, 0x11, 0x0E], // 'S'
    [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04], // 'T'
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E], // 'U'
    [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04], // 'V'
    [0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11], // 'W'
    [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11], // 'X'
    [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04], // 'Y'
    [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F], // 'Z'
    [0x0E, 0x08, 0x08, 0x08, 0x08, 0x08, 0x0E], // '['
    [0x10, 0x10, 0x08, 0x04, 0x02, 0x01, 0x01], // '\\'
    [0x0E, 0x02, 0x02, 0x02, 0x02, 0x02, 0x0E], // ']'
    [0x04, 0x0A, 0x11, 0x00, 0x00, 0x00, 0x00], // '^'
    [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F], // '_'
    [0x08, 0x04, 0x02, 0x00, 0x00, 0x00, 0x00], // '`'
    [0x00, 0x00, 0x0E, 0x01, 0x0F, 0x11, 0x0F], // 'a'
    [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x1E], // 'b'
    [0x00, 0x00, 0x0E, 0x10, 0x10, 0x11, 0x0E], // 'c'
    [0x01, 0x01, 0x0D, 0x13, 0x11, 0x11, 0x0F], // 'd'
    [0x00, 0x00, 0x0E, 0x11, 0x1F, 0x10, 0x0E], // 'e'
    [0x06, 0x09, 0x08, 0x1C, 0x08, 0x08, 0x08], // 'f'
    [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x0E], // 'g'
    [0x10, 0x10, 0x16, 0x19, 0x11, 0x11, 0x11], // 'h'
    [0x04, 0x00, 0x0C, 0x04, 0x04, 0x04, 0x0E], // 'i'
    [0x02, 0x00, 0x06, 0x02, 0x02, 0x12, 0x0C], // 'j'
    [0x10, 0x10, 0x12, 0x14, 0x18, 0x14, 0x12], // 'k'
    [0x0C, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E], // 'l'
    [0x00, 0x00, 0x1A, 0x15, 0x15, 0x15, 0x11], // 'm'
    [0x00, 0x00, 0x16, 0x19, 0x11, 0x11, 0x11], // 'n'
    [0x00, 0x00, 0x0E, 0x11, 0x11, 0x11, 0x0E], // 'o'
    [0x00, 0x00, 0x1E, 0x11, 0x1E, 0x10, 0x10], // 'p'
    [0x00, 0x00, 0x0F, 0x11, 0x0F, 0x01, 0x01], // 'q'
    [0x00, 0x00, 0x16, 0x19, 0x10, 0x10, 0x10], // 'r'
    [0x00, 0x00, 0x0E, 0x10, 0x0E, 0x01, 0x1E], // 's'
    [0x08, 0x08, 0x1C, 0x08, 0x08, 0x09, 0x06], // 't'
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x13, 0x0D], // 'u'
    [0x00, 0x00, 0x11, 0x11, 0x11, 0x0A, 0x04], // 'v'
    [0x00, 0x00, 0x11, 0x11, 0x15, 0x15, 0x0A], // 'w'
    [0x00, 0x00, 0x11, 0x0A, 0x04, 0x0A, 0x11], // 'x'
    [0x00, 0x00, 0x11, 0x11, 0x0F, 0x01, 0x0E], // 'y'
    [0x00, 0x00, 0x1F, 0x02, 0x04, 0x08, 0x1F], // 'z'
    [0x02, 0x04, 0x04, 0x08, 0x04, 0x04, 0x02], // '{'
    [0x04, 0x04, 0x04, 0x00, 0x04, 0x04, 0x04], // '|'
    [0x08, 0x04, 0x04, 0x02, 0x04, 0x04, 0x08], // '}'
    [0x00, 0x00, 0x08, 0x15, 0x02, 0x00, 0x00], // '~'
];

fn glyph_5x7(ch: char) -> [u8; 7] {
    let code = ch as u32;
    if (0x20..=0x7E).contains(&code) {
        GLYPH_5X7_SPACE_TO_TILDE[(code - 0x20) as usize]
    } else {
        GLYPH_5X7_SPACE_TO_TILDE[(b'?' - 0x20) as usize]
    }
}

fn collect_vector_label_rects(
    text: &str,
    center_x: f64,
    top_y: f64,
    cell_px: f64,
    out: &mut Vec<(f64, f64, f64, f64)>,
) {
    let chars: Vec<char> = text.chars().collect();
    if chars.is_empty() || cell_px <= 0.0 {
        return;
    }
    let advance = 6.0 * cell_px;
    let total_w = chars.len() as f64 * advance - cell_px;
    let start_x = center_x - total_w * 0.5;
    for (ci, ch) in chars.iter().enumerate() {
        let rows = glyph_5x7(*ch);
        let gx = start_x + ci as f64 * advance;
        for (ry, &mask) in rows.iter().enumerate() {
            let py = top_y + ry as f64 * cell_px;
            let mut col = 0u8;
            while col < 5 {
                if ((mask >> (4 - col)) & 1) == 0 {
                    col += 1;
                    continue;
                }
                let run_start = col;
                while col < 5 && ((mask >> (4 - col)) & 1) != 0 {
                    col += 1;
                }
                let rx = gx + f64::from(run_start) * cell_px;
                let rw = f64::from(col - run_start) * cell_px;
                out.push((rx, py, rw, cell_px));
            }
        }
    }
}

fn append_rects_svg_path(svg: &mut String, rects: &[(f64, f64, f64, f64)], fg_hex: &str) {
    if rects.is_empty() {
        return;
    }
    let mut d = String::new();
    for &(rx, py, rw, rh) in rects {
        let _ = write!(d, "M{rx:.3} {py:.3}h{rw:.3}v{rh:.3}h-{rw:.3}z");
    }
    let _ = write!(svg, r##"<path d="{d}" fill="#{fg_hex}"/>"##);
}

// ---------------------------------------------------------------------------
// Offline Vector Geometry & SVG Renderer
// ---------------------------------------------------------------------------

/// Offline vector barcode/QR geometry in viewBox coordinates plus target typographic point bounds.
#[derive(Debug, Clone, PartialEq)]
pub struct BarcodeVectorGeometry {
    /// Logical coordinate width.
    pub view_width: f64,
    /// Logical coordinate height.
    pub view_height: f64,
    /// Target physical width in points (`width_emu / 12700`).
    pub width_pt: f64,
    /// Target physical height in points (`height_emu / 12700`).
    pub height_pt: f64,
    /// Normalized 6-digit uppercase RGB foreground hex color.
    pub fg_hex: String,
    /// Optional 6-digit uppercase RGB background hex color.
    pub bg_hex: Option<String>,
    /// Foreground module/bar rectangles `(x, y, w, h)` in viewBox units.
    pub rects: Vec<(f64, f64, f64, f64)>,
    /// Vector-stroked human-readable label glyph rectangles `(x, y, w, h)` in viewBox units.
    pub label_rects: Vec<(f64, f64, f64, f64)>,
}

fn emu_to_svg_px(width_emu: i64, height_emu: i64) -> (f64, f64) {
    let raw_w = (width_emu as f64 / EMU_PER_INCH) * SVG_DPI;
    let raw_h = (height_emu as f64 / EMU_PER_INCH) * SVG_DPI;
    let max_dim = raw_w.max(raw_h);
    if max_dim > MAX_SVG_PX {
        let scale = MAX_SVG_PX / max_dim;
        ((raw_w * scale).max(1.0), (raw_h * scale).max(1.0))
    } else {
        (raw_w.clamp(1.0, MAX_SVG_PX), raw_h.clamp(1.0, MAX_SVG_PX))
    }
}

fn build_qr_geometry(spec: &BarcodeSpec) -> Result<BarcodeVectorGeometry, StoreRejection> {
    let qr = encode_qr_matrix(spec.payload.as_bytes(), spec.ec_level)?;
    let quiet = 4usize;
    let vw = (qr.size + quiet * 2) as f64;
    let label_str: String = if spec.show_human_text {
        let chars: Vec<char> = spec.payload.chars().collect();
        if chars.len() > 28 {
            let mut s: String = chars[..25].iter().collect();
            s.push_str("...");
            s
        } else {
            spec.payload.clone()
        }
    } else {
        String::new()
    };
    let cell_px = if label_str.is_empty() {
        0.0
    } else {
        let target_w = (vw - 4.0).max(8.0);
        let units = (label_str.chars().count() as f64 * 6.0 - 1.0).max(1.0);
        (target_w / units).clamp(0.22, 0.55)
    };
    let text_zone = if label_str.is_empty() {
        0.0
    } else {
        cell_px * 7.0 + 1.5
    };
    let vh = vw + text_zone;

    let mut rects = Vec::new();
    for r in 0..qr.size {
        let mut c = 0usize;
        while c < qr.size {
            if !qr.module(r, c) {
                c += 1;
                continue;
            }
            let start_c = c;
            while c < qr.size && qr.module(r, c) {
                c += 1;
            }
            rects.push((
                (start_c + quiet) as f64,
                (r + quiet) as f64,
                (c - start_c) as f64,
                1.0,
            ));
        }
    }

    let mut label_rects = Vec::new();
    if !label_str.is_empty() {
        collect_vector_label_rects(&label_str, vw * 0.5, vw - 0.5, cell_px, &mut label_rects);
    }

    Ok(BarcodeVectorGeometry {
        view_width: vw,
        view_height: vh,
        width_pt: spec.width_emu as f64 / 12_700.0,
        height_pt: spec.height_emu as f64 / 12_700.0,
        fg_hex: spec.fg_hex.clone(),
        bg_hex: spec.bg_hex.clone(),
        rects,
        label_rects,
    })
}

fn build_1d_bars_geometry(
    total_modules: usize,
    bars: &[(usize, usize, bool)],
    label_groups: &[(&str, f64, f64)],
    spec: &BarcodeSpec,
) -> BarcodeVectorGeometry {
    let vw = total_modules as f64;
    let aspect = (spec.height_emu as f64 / spec.width_emu as f64).clamp(0.18, 2.0);
    let vh = (vw * aspect).clamp(26.0, vw * 2.0);
    let top_pad = 2.0;
    let bottom_pad = 2.0;
    let text_h = if spec.show_human_text {
        (vh * 0.22).clamp(7.0, 14.0)
    } else {
        0.0
    };
    let bar_h = (vh - top_pad - bottom_pad - text_h).max(12.0);
    let guard_extra = if spec.show_human_text && bars.iter().any(|b| b.2) {
        (text_h * 0.45).clamp(2.5, 5.0)
    } else {
        0.0
    };

    let rects = bars
        .iter()
        .map(|&(x, w, is_guard)| {
            let h = if is_guard { bar_h + guard_extra } else { bar_h };
            (x as f64, top_pad, w as f64, h)
        })
        .collect();

    let mut label_rects = Vec::new();
    if spec.show_human_text {
        let label_top = top_pad + bar_h + (text_h * 0.18);
        for &(text, center_x, max_w) in label_groups {
            let char_cnt = text.chars().count().max(1);
            let units = (char_cnt as f64 * 6.0 - 1.0).max(1.0);
            let max_cell_h = (text_h * 0.72) / 7.0;
            let max_cell_w = max_w / units;
            let cell_px = max_cell_h.min(max_cell_w).clamp(0.35, 1.5);
            collect_vector_label_rects(text, center_x, label_top, cell_px, &mut label_rects);
        }
    }

    BarcodeVectorGeometry {
        view_width: vw,
        view_height: vh,
        width_pt: spec.width_emu as f64 / 12_700.0,
        height_pt: spec.height_emu as f64 / 12_700.0,
        fg_hex: spec.fg_hex.clone(),
        bg_hex: spec.bg_hex.clone(),
        rects,
        label_rects,
    }
}

/// Validates `spec` and computes offline vector rectangle geometry for layout and rendering.
pub fn encode_barcode_vector_geometry(
    spec: &BarcodeSpec,
) -> Result<BarcodeVectorGeometry, StoreRejection> {
    let clean = spec.normalized()?;
    match clean.symbology {
        BarcodeSymbology::QrCode => build_qr_geometry(&clean),
        BarcodeSymbology::Code128 => {
            let (total_w, raw_bars) = encode_code128_bars(&clean.payload)?;
            let bars: Vec<(usize, usize, bool)> =
                raw_bars.into_iter().map(|(x, w)| (x, w, false)).collect();
            let center = total_w as f64 * 0.5;
            let avail_w = (total_w.saturating_sub(20)) as f64;
            Ok(build_1d_bars_geometry(
                total_w,
                &bars,
                &[(&clean.payload, center, avail_w)],
                &clean,
            ))
        }
        BarcodeSymbology::Ean13 => {
            let ean = encode_ean13_bars(&clean.payload)?;
            let full: String = ean.digits.iter().map(|d| char::from(b'0' + d)).collect();
            let d0 = &full[0..1];
            let left_grp = &full[1..7];
            let right_grp = &full[7..13];
            Ok(build_1d_bars_geometry(
                ean.total_w,
                &ean.bars,
                &[
                    (d0, 5.5, 7.0),
                    (left_grp, 35.0, 39.0),
                    (right_grp, 82.0, 39.0),
                ],
                &clean,
            ))
        }
        BarcodeSymbology::Code39 => {
            let (total_w, raw_bars) = encode_code39_bars(&clean.payload)?;
            let bars: Vec<(usize, usize, bool)> =
                raw_bars.into_iter().map(|(x, w)| (x, w, false)).collect();
            let label = format!("*{}*", clean.payload);
            let center = total_w as f64 * 0.5;
            let avail_w = (total_w.saturating_sub(20)) as f64;
            Ok(build_1d_bars_geometry(
                total_w,
                &bars,
                &[(&label, center, avail_w)],
                &clean,
            ))
        }
    }
}

fn start_svg(vw: f64, vh: f64, width_px: f64, height_px: f64, bg_hex: Option<&str>) -> String {
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {vw:.3} {vh:.3}" width="{width_px:.2}" height="{height_px:.2}">"#,
    );
    if let Some(bg) = bg_hex {
        let _ = write!(
            svg,
            r##"<rect x="0" y="0" width="{vw:.3}" height="{vh:.3}" fill="#{bg}"/>"##
        );
    }
    svg
}

/// Validates `spec` and renders a strictly offline SVG (`<svg xmlns="http://www.w3.org/2000/svg" ...>`).
pub fn render_barcode_svg(spec: &BarcodeSpec) -> Result<String, StoreRejection> {
    let clean = spec.normalized()?;
    let geom = encode_barcode_vector_geometry(&clean)?;
    let (w_px, h_px) = emu_to_svg_px(clean.width_emu, clean.height_emu);
    let mut svg = start_svg(
        geom.view_width,
        geom.view_height,
        w_px,
        h_px,
        geom.bg_hex.as_deref(),
    );
    for &(x, y, w, h) in &geom.rects {
        let _ = write!(
            svg,
            r##"<rect x="{x}" y="{y:.3}" width="{w}" height="{h:.3}" fill="#{}"/>"##,
            geom.fg_hex
        );
    }
    append_rects_svg_path(&mut svg, &geom.label_rects, &geom.fg_hex);
    svg.push_str("</svg>");
    Ok(svg)
}

// ---------------------------------------------------------------------------
// OOXML DrawingML `<a:ext uri="{ROCX_BARCODE_EXT_URI}">` Metadata Helpers
// ---------------------------------------------------------------------------

fn unprefixed_attr(local: &str, value: impl Into<Box<str>>) -> OoxmlAttribute {
    OoxmlAttribute::new(XmlNamespace::None, local, None, value)
}

fn a_elem(
    alloc: &mut NodeIdAllocator,
    local: &str,
    attrs: Vec<OoxmlAttribute>,
    children: Vec<OoxmlNode>,
) -> Arc<OoxmlElement> {
    Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::A,
        namespace: XmlNamespace::DrawingMl,
        local_name: Arc::from(local),
        meta: None,
        attributes: attrs.into_boxed_slice(),
        children: children.into_boxed_slice(),
    })
}

pub(crate) fn is_barcode_ext(node: &OoxmlNode) -> bool {
    node.as_element().is_some_and(|e| {
        e.namespace == XmlNamespace::DrawingMl
            && e.local_name.as_ref() == "ext"
            && e.attr(&XmlNamespace::None, "uri") == Some(ROCX_BARCODE_EXT_URI)
    })
}

pub(crate) fn build_barcode_ext_node(
    spec: &BarcodeSpec,
    alloc: &mut NodeIdAllocator,
) -> Result<OoxmlNode, StoreRejection> {
    let norm = spec.normalized()?;
    let mut attrs = vec![
        unprefixed_attr("symbology", symbology_id_str(norm.symbology)),
        unprefixed_attr("payload", norm.payload),
        unprefixed_attr("ecLevel", ec_level_id_str(norm.ec_level)),
        unprefixed_attr("fg", norm.fg_hex),
        unprefixed_attr("showText", if norm.show_human_text { "1" } else { "0" }),
        unprefixed_attr("widthEmu", norm.width_emu.to_string()),
        unprefixed_attr("heightEmu", norm.height_emu.to_string()),
    ];
    if let Some(bg) = norm.bg_hex {
        attrs.push(unprefixed_attr("bg", bg));
    }
    let meta_elem = Arc::new(OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::Custom,
        namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
        local_name: Arc::from("barcode"),
        meta: ElementMeta::from_parts(
            Some(Arc::from("rocx")),
            Arc::from([NamespaceBinding {
                prefix: "rocx".to_owned(),
                namespace: XmlNamespace::from_uri(ROCX_EXT_NS),
            }]),
        ),
        attributes: attrs.into_boxed_slice(),
        children: Box::new([]),
    });
    Ok(OoxmlNode::Element(a_elem(
        alloc,
        "ext",
        vec![unprefixed_attr("uri", ROCX_BARCODE_EXT_URI)],
        vec![OoxmlNode::Element(meta_elem)],
    )))
}

fn find_drawing_extent_emu(drawing: &OoxmlElement) -> Option<(i64, i64)> {
    for top in &drawing.children {
        let Some(container) = top.as_element() else {
            continue;
        };
        if !matches!(
            container.kind,
            NodeKind::InlineDrawing | NodeKind::AnchoredDrawing
        ) {
            continue;
        }
        for c in &container.children {
            let Some(ce) = c.as_element() else {
                continue;
            };
            if ce.kind == NodeKind::DrawingExtent
                && let Some(cx_raw) = ce.attr(&XmlNamespace::None, "cx")
                && let Some(cy_raw) = ce.attr(&XmlNamespace::None, "cy")
                && let Some(cx) = parse_i64_bytes(cx_raw.as_bytes())
                && let Some(cy) = parse_i64_bytes(cy_raw.as_bytes())
                && cx > 0
                && cy > 0
            {
                return Some((cx, cy));
            }
        }
    }
    None
}

fn find_barcode_ext_elem(elem: &OoxmlElement) -> Option<&OoxmlElement> {
    if elem.namespace == XmlNamespace::DrawingMl
        && elem.local_name.as_ref() == "ext"
        && elem.attr(&XmlNamespace::None, "uri") == Some(ROCX_BARCODE_EXT_URI)
    {
        for c in &elem.children {
            if let Some(ce) = c.as_element()
                && ce.local_name.as_ref() == "barcode"
            {
                return Some(ce);
            }
        }
    }
    for c in &elem.children {
        if let Some(ce) = c.as_element()
            && let Some(found) = find_barcode_ext_elem(ce)
        {
            return Some(found);
        }
    }
    None
}

/// Reads lossless [`BarcodeSpec`] metadata stored inside `<a:ext uri="{ROCX_BARCODE_EXT_URI}">` on `drawing`.
#[must_use]
pub fn read_barcode_spec(drawing: &OoxmlElement) -> Option<BarcodeSpec> {
    let bc = find_barcode_ext_elem(drawing)?;
    let symbology = parse_symbology_str(bc.attr(&XmlNamespace::None, "symbology")?)?;
    let payload = bc.attr(&XmlNamespace::None, "payload")?.to_owned();
    let ec_level = bc
        .attr(&XmlNamespace::None, "ecLevel")
        .and_then(parse_ec_level_str)
        .unwrap_or_default();
    let fg_hex = bc
        .attr(&XmlNamespace::None, "fg")
        .and_then(|s| normalize_hex_rgb(s).ok())?;
    let bg_hex = match bc.attr(&XmlNamespace::None, "bg") {
        Some(raw) if !raw.trim().is_empty() => Some(normalize_hex_rgb(raw).ok()?),
        _ => None,
    };
    let show_human_text = matches!(
        bc.attr(&XmlNamespace::None, "showText").map(str::trim),
        Some("1" | "true")
    );
    let fallback_w = bc
        .attr(&XmlNamespace::None, "widthEmu")
        .and_then(|s| parse_i64_bytes(s.as_bytes()))
        .unwrap_or(DEFAULT_BARCODE_WIDTH_EMU);
    let fallback_h = bc
        .attr(&XmlNamespace::None, "heightEmu")
        .and_then(|s| parse_i64_bytes(s.as_bytes()))
        .unwrap_or(DEFAULT_BARCODE_HEIGHT_EMU);
    let (width_emu, height_emu) =
        find_drawing_extent_emu(drawing).unwrap_or((fallback_w, fallback_h));
    let spec = BarcodeSpec {
        symbology,
        payload,
        ec_level,
        fg_hex,
        bg_hex,
        show_human_text,
        width_emu,
        height_emu,
    };
    spec.validate().ok()?;
    Some(spec)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use rocx_contracts::{BarcodeSymbology, QrErrorCorrection};

    use super::{
        BarcodeSpec, CODE39_MAX_CHARS, CODE128_MAX_CHARS, CODE128_PATTERNS, QR_EC_SPECS,
        ST_POSITIVE_COORDINATE_MAX, bch_18_6_version, code39_pattern_mask, encode_qr_matrix,
        normalize_hex_rgb, render_barcode_svg, verify_gf256_rs_syndrome,
    };

    #[test]
    fn qr_tables_version_bits_and_capacity_bounds_match_iso_18004() {
        const EXPECTED_TOTAL_CW: [usize; 10] = [26, 44, 70, 100, 134, 172, 196, 242, 292, 346];
        for (v_idx, row) in QR_EC_SPECS.iter().enumerate() {
            let expected = EXPECTED_TOTAL_CW[v_idx];
            for entry in row {
                assert_eq!(entry.version as usize, v_idx + 1);
                let data_cw = entry.total_data_cw();
                let blocks = entry.g1_blocks + entry.g2_blocks;
                assert_eq!(data_cw + blocks * entry.ec_cw_per_block, expected);
            }
        }

        // Version 7 BCH(18, 6) == 0x07C94; verify Version 7..=10 matrix encodes & decodes cleanly.
        assert_eq!(bch_18_6_version(7), 0x07C94);
        let payload_v7 = vec![b'A'; 150]; // Exceeds V6-L (134), fits V7-L (154)
        let qr7 = encode_qr_matrix(&payload_v7, QrErrorCorrection::L).expect("QR V7-L");
        assert_eq!(qr7.version, 7);
        assert_eq!(qr7.size, 45);
        // Check LSB bit 0 of 0x07C94 (0) and bit 2 (1) in both 6x3 and 3x6 version info blocks.
        assert!(!qr7.module(qr7.size - 11, 0));
        assert!(!qr7.module(0, qr7.size - 11));
        assert!(qr7.module(qr7.size - 9, 0));
        assert!(qr7.module(0, qr7.size - 9));

        // 256 UTF-8 bytes fits Version 10-L (271 capacity), rejects 257 bytes and rejects 10-H.
        let payload_256 = "B".repeat(256);
        let qr10 =
            encode_qr_matrix(payload_256.as_bytes(), QrErrorCorrection::L).expect("QR V10-L");
        assert_eq!(qr10.version, 10);
        assert_eq!(qr10.size, 57);
        assert!(encode_qr_matrix(payload_256.as_bytes(), QrErrorCorrection::H).is_err());
        assert!(encode_qr_matrix(&[b'X'; 257], QrErrorCorrection::L).is_err());
        assert!(encode_qr_matrix(b"", QrErrorCorrection::M).is_err());

        // RS syndrome fails when corrupted by 1 bit.
        let qr1 = encode_qr_matrix(b"HELLO", QrErrorCorrection::M).unwrap();
        let mut cw = qr1.decode_unmasked_codewords();
        assert!(verify_gf256_rs_syndrome(&cw, 10));
        cw[0] ^= 0x01;
        assert!(!verify_gf256_rs_syndrome(&cw, 10));
    }

    #[test]
    fn code128_and_code39_tables_satisfy_mathematical_invariants_and_bounds() {
        // Code 128 patterns 0..=105: all distinct, 6 runs in 1..=4, sum 11, even bar sum.
        let mut seen_128 = BTreeSet::new();
        for pat in &CODE128_PATTERNS {
            assert!(seen_128.insert(*pat), "duplicate Code 128 pattern {pat:?}");
            assert!(pat.iter().all(|&w| (1..=4).contains(&w)));
            assert_eq!(pat.iter().map(|&w| usize::from(w)).sum::<usize>(), 11);
            let bar_sum = usize::from(pat[0]) + usize::from(pat[2]) + usize::from(pat[4]);
            assert_eq!(bar_sum % 2, 0);
        }
        assert_eq!(seen_128.len(), 106);

        // Code 39 patterns: all 44 chars distinct, 9 bits with exactly 3 wide bits.
        let valid_39 = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-. $/+%*";
        let mut seen_39 = BTreeSet::new();
        for &ch in valid_39 {
            let mask = code39_pattern_mask(ch).expect("valid Code 39 char");
            assert_eq!(mask.count_ones(), 3, "char `{}`", char::from(ch));
            assert!(seen_39.insert(mask));
        }
        assert_eq!(seen_39.len(), 44);

        // Bounds checks.
        let base = BarcodeSpec::default();
        assert!(
            BarcodeSpec {
                symbology: BarcodeSymbology::Code128,
                payload: "A".repeat(CODE128_MAX_CHARS),
                ..base.clone()
            }
            .validate()
            .is_ok()
        );
        assert!(
            BarcodeSpec {
                symbology: BarcodeSymbology::Code128,
                payload: "A".repeat(CODE128_MAX_CHARS + 1),
                ..base.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            BarcodeSpec {
                symbology: BarcodeSymbology::Code39,
                payload: "Z".repeat(CODE39_MAX_CHARS),
                ..base.clone()
            }
            .validate()
            .is_ok()
        );
        assert!(
            BarcodeSpec {
                symbology: BarcodeSymbology::Code39,
                payload: "Z".repeat(CODE39_MAX_CHARS + 1),
                ..base.clone()
            }
            .validate()
            .is_err()
        );

        // Hex, XML, EMU, and EAN-13 length validation.
        assert_eq!(normalize_hex_rgb(" #1a2b3c ").unwrap(), "1A2B3C");
        assert!(normalize_hex_rgb("12345").is_err());
        assert!(
            BarcodeSpec {
                width_emu: 0,
                ..base.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            BarcodeSpec {
                height_emu: ST_POSITIVE_COORDINATE_MAX + 1,
                ..base.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            BarcodeSpec {
                payload: "bad\x00xml".to_owned(),
                ..base.clone()
            }
            .validate()
            .is_err()
        );
        assert!(
            BarcodeSpec {
                symbology: BarcodeSymbology::Ean13,
                payload: "12345678901".to_owned(),
                ..base.clone()
            }
            .validate()
            .is_err()
        );

        // SVG output with leading '#' normalizes cleanly.
        let svg = render_barcode_svg(&BarcodeSpec {
            fg_hex: "#aabbcc".to_owned(),
            bg_hex: Some("#112233".to_owned()),
            ..base
        })
        .expect("render with # hex");
        assert!(svg.contains(r##"fill="#AABBCC""##));
        assert!(svg.contains(r##"fill="#112233""##));
    }

    #[test]
    fn encode_barcode_vector_geometry_covers_qr_and_1d_variants() {
        use super::encode_barcode_vector_geometry;

        let base = BarcodeSpec::default();
        let qr = encode_barcode_vector_geometry(&base).expect("qr vector geometry");
        assert!((qr.width_pt - 144.0).abs() < 0.01);
        assert!((qr.height_pt - 144.0).abs() < 0.01);
        assert!(!qr.rects.is_empty());
        assert!(!qr.label_rects.is_empty());

        let qr_no_label = encode_barcode_vector_geometry(&BarcodeSpec {
            show_human_text: false,
            ..base.clone()
        })
        .expect("qr without label");
        assert!(qr_no_label.label_rects.is_empty());

        let code128 = encode_barcode_vector_geometry(&BarcodeSpec {
            symbology: BarcodeSymbology::Code128,
            payload: "ABC-1234".to_owned(),
            fg_hex: "#123456".to_owned(),
            bg_hex: None,
            show_human_text: true,
            width_emu: 1_828_800,
            height_emu: 914_400,
            ..base.clone()
        })
        .expect("code128 geometry");
        assert_eq!(code128.fg_hex, "123456");
        assert_eq!(code128.bg_hex, None);
        assert!((code128.width_pt - 144.0).abs() < 0.01);
        assert!(!code128.rects.is_empty());
        assert!(!code128.label_rects.is_empty());

        let code39_no_label = encode_barcode_vector_geometry(&BarcodeSpec {
            symbology: BarcodeSymbology::Code39,
            payload: "ROC X".to_owned(),
            show_human_text: false,
            ..base.clone()
        })
        .expect("code39 geometry");
        assert!(!code39_no_label.rects.is_empty());
        assert!(code39_no_label.label_rects.is_empty());

        let ean13 = encode_barcode_vector_geometry(&BarcodeSpec {
            symbology: BarcodeSymbology::Ean13,
            payload: "4006381333931".to_owned(),
            show_human_text: true,
            ..base
        })
        .expect("ean13 geometry");
        assert!(!ean13.rects.is_empty());
        assert!(!ean13.label_rects.is_empty());
    }
}
