//! Layout builders 6-10: Meeting Minutes, Academic Paper, Event Flyer, Award Certificate, Project Proposal.

use crate::errors::StoreError;

use super::ooxml_builder::{
    DotxPackageParts, ParaOptions, RunStyle, ScriptFontProfile, ThemePalette, assemble_dotx_zip,
    build_footer_xml, build_header_xml, build_numbering_xml, build_para, build_run,
    build_settings_xml, build_styles_xml, build_theme_xml,
};
use super::strings::LocaleTemplateStrings;
use super::table_helpers::{
    CellMargins, CellOptions, GeomKind, SectOptions, TableBordersKind, body_para,
    build_banner_block, build_callout_box, build_cell, build_row, build_sect_pr, build_table,
    geom_for_kind, heading_para, list_para, spacer_para, text_cell, wrap_document_xml,
};

mod academic_paper;
pub use self::academic_paper::{build_academic_paper, build_meeting_minutes};

mod award_certificate;
pub use self::award_certificate::{
    build_award_certificate, build_event_flyer, build_project_proposal,
};
