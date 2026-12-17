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

mod encode_qr_matrix;
#[cfg(test)]
use self::encode_qr_matrix::bch_18_6_version;
use self::encode_qr_matrix::{
    build_gf256, compute_ean13_digits, encode_code128_bars, push_ean_bits, read_zigzag_bits,
    reverse_7bits, select_qr_version, validate_code128_payload,
};
pub use self::encode_qr_matrix::{
    code128_checksum_and_patterns, ec_level_id_str, encode_qr_matrix, normalize_hex_rgb,
    parse_ec_level_str, parse_symbology_str, symbology_id_str, verify_gf256_rs_syndrome,
};

mod qr_geometry;
#[cfg(test)]
use self::qr_geometry::code39_pattern_mask;
use self::qr_geometry::validate_code39_payload;
pub(crate) use self::qr_geometry::{build_barcode_ext_node, is_barcode_ext};
pub use self::qr_geometry::{
    encode_barcode_vector_geometry, read_barcode_spec, render_barcode_svg,
};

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

struct Gf256 {
    exp: [u8; 512],
    log: [u8; 256],
}

const GF256: Gf256 = build_gf256();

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

struct Ean13Encoded {
    total_w: usize,
    bars: Vec<(usize, usize, bool)>,
    digits: [u8; 13],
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

#[cfg(test)]
mod tests;
