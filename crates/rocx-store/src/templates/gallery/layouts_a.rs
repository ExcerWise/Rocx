//! Layout builders 1-5: Modern Resume, Business Letter, Executive Report, Service Invoice, Newsletter.

use std::fmt::Write as _;

use crate::errors::StoreError;

use super::ooxml_builder::{
    DotxPackageParts, ParaOptions, RunStyle, ScriptFontProfile, ThemePalette, assemble_dotx_zip,
    build_footer_xml, build_header_xml, build_multiline_run, build_numbering_xml, build_para,
    build_run, build_settings_xml, build_styles_xml, build_theme_xml,
};
use super::strings::LocaleTemplateStrings;
use super::table_helpers::{
    CellMargins, CellOptions, GeomKind, SectOptions, TableBordersKind, body_para,
    build_banner_block, build_callout_box, build_cell, build_row, build_sect_pr, build_table,
    geom_for_kind, heading_para, list_para, spacer_para, text_cell, wrap_document_xml,
};

mod business_letter;
pub use self::business_letter::{build_business_letter, build_modern_resume};

mod service_invoice;
pub use self::service_invoice::{build_executive_report, build_newsletter, build_service_invoice};
