//! Hancom HWPX (KS X 6101 / OWPML) container, header tables, importer, limits, and unit conversions.

pub mod header;
pub mod import;
pub mod package;
pub mod units;

pub use import::import_hwpx_to_package;

use crate::{DocumentImporter, FormatId, ImportOptions, ImportResult, IoError};

/// Hancom HWPX (KS X 6101 / OWPML) document importer codec.
#[derive(Debug, Clone, Copy, Default)]
pub struct HwpxCodec;

impl DocumentImporter for HwpxCodec {
    fn format(&self) -> FormatId {
        FormatId::Hwpx
    }

    fn is_lossy(&self) -> bool {
        true
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        import_hwpx_to_package(bytes, opts)
    }
}
