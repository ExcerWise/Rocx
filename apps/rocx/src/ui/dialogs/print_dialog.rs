//! Native PDF-backed Print Dialog model, imposition preview planner, and async OS print dispatcher.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, BorderStyle, Bounds, Corners, Edges, IntoElement as _, PaintQuad,
    ParentElement as _, RenderImage, Styled as _, WeakEntity, canvas, div, point, px, size,
    transparent_black,
};
use rocx_commands::{EditorSession, PathSandbox};
use rocx_contracts::{DuplexMode, PrintColorMode, PrintCommentsMode};
use rocx_fonts::{DiscoveryMode, FontRegistry};
use rocx_i18n::Catalog;
use rocx_paint_ir::PageDisplayList;
use rocx_paint_ir::Rgba8;
use rocx_paint_ir::painter::{PaintOptions, paint_document_layout_with_semantics};
use rocx_print::{
    BookletBinding, ImpositionMode, MAX_COPIES, NUpCount, NUpOrder, PaperTrayInfo, PrintError,
    PrintJobConfig, PrintParity, PrintPipelineConfig, PrintableCommentItem, PrinterCapabilityInfo,
    SheetSize, apply_print_color_mode, apply_print_comments_mode, build_print_pdf_with_comments,
    build_print_plan, impose_display_lists, submit_pdf_to_os_print_with_options,
};
use rocx_render::{FontRegistryGlyphProvider, TileRequest, rasterize_page_tile};
use rocx_review::CommentService;
use rocx_store::{
    PAPER_FORMATS, PaperFormatSpec, default_paper_format_id_for_lang, detect_paper_format_id,
    paper_format_by_id,
};

use crate::measurement::{LengthUnit, MeasurementSystem, format_length};
use crate::tile_cache::rgba_tile_into_render_image;
use crate::ui::AppWorkspaceView;
use crate::ui::status_bar::{find_wml_child, resolve_caret_formatting};

use super::formatting_dialogs::{find_body_sect_pr, paper_format_option_label, parse_attr_i32};
use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, close_active_modal, error_banner, fmt_key, form_grid_pair,
    form_row, info_banner, input_control_full_width, option_pill, parse_bounded_usize,
    radio_horizontal_for_narrow_pane, render_checkbox_line, render_dropdown_index_selector,
    render_dropdown_selector, render_radio_selector, render_radio_selector_with_disabled,
    section_heading,
};

const TWIPS_PER_PT: f64 = 20.0;

const PREVIEW_MAX_WIDTH_PX: u32 = 800;
const PREVIEW_MAX_HEIGHT_PX: u32 = 1040;
pub const PRINT_PREVIEW_BOX_MAX_W_PX: f32 = 280.0;
pub const PRINT_PREVIEW_BOX_MAX_H_PX: f32 = 360.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImpositionChoice {
    #[default]
    Single,
    NUp2,
    NUp4,
    NUp6,
    NUp9,
    NUp16,
    BookletLeft,
    BookletRight,
}

impl ImpositionChoice {
    #[must_use]
    pub const fn to_mode(self) -> ImpositionMode {
        match self {
            Self::Single => ImpositionMode::Single,
            Self::NUp2 => ImpositionMode::NUp {
                pages_per_sheet: NUpCount::Two,
                order: NUpOrder::LeftToRightTopToBottom,
                draw_borders: false,
            },
            Self::NUp4 => ImpositionMode::NUp {
                pages_per_sheet: NUpCount::Four,
                order: NUpOrder::LeftToRightTopToBottom,
                draw_borders: false,
            },
            Self::NUp6 => ImpositionMode::NUp {
                pages_per_sheet: NUpCount::Six,
                order: NUpOrder::LeftToRightTopToBottom,
                draw_borders: false,
            },
            Self::NUp9 => ImpositionMode::NUp {
                pages_per_sheet: NUpCount::Nine,
                order: NUpOrder::LeftToRightTopToBottom,
                draw_borders: false,
            },
            Self::NUp16 => ImpositionMode::NUp {
                pages_per_sheet: NUpCount::Sixteen,
                order: NUpOrder::LeftToRightTopToBottom,
                draw_borders: false,
            },
            Self::BookletLeft => ImpositionMode::Booklet {
                binding: BookletBinding::Left,
                draw_fold_marks: true,
            },
            Self::BookletRight => ImpositionMode::Booklet {
                binding: BookletBinding::Right,
                draw_fold_marks: true,
            },
        }
    }
}

mod print;
#[cfg(test)]
pub(crate) use self::print::print_sheet_dropdown_options;
pub(super) use self::print::{build_print_dialog, title_stem_from_path};
use self::print::{
    collect_printable_comments, default_printer_list, detect_sheet_size_from_session,
    find_paper_format_const, remap_pages_and_comments_for_plan, select_print_dialog_printer,
};
pub use self::print::{
    execute_print_submission_sync, execute_print_submission_with_comments_sync,
    fit_print_preview_sheet_size, print_preview_box_dimensions, rasterize_print_preview_sheet,
};
#[cfg(test)]
use self::print::{fit_print_preview_rect, print_preview_sheet_aspect_pt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SheetSizeChoice {
    Preset(&'static PaperFormatSpec),
    Custom { width_twips: u32, height_twips: u32 },
}

impl Default for SheetSizeChoice {
    fn default() -> Self {
        Self::LETTER
    }
}

impl SheetSizeChoice {
    pub const LETTER: Self = Self::Preset(find_paper_format_const("letter"));
    pub const A4: Self = Self::Preset(find_paper_format_const("a4"));
    pub const LEGAL: Self = Self::Preset(find_paper_format_const("legal"));

    #[must_use]
    pub fn from_preset_id(id: &str) -> Self {
        paper_format_by_id(id).map_or(Self::LETTER, Self::Preset)
    }

    #[must_use]
    pub const fn preset_id(self) -> &'static str {
        match self {
            Self::Preset(spec) => spec.id,
            Self::Custom { .. } => "custom",
        }
    }

    #[must_use]
    pub fn to_sheet_size(self) -> Option<SheetSize> {
        let (width_twips, height_twips) = match self {
            Self::Preset(spec) => (spec.width_twips, spec.height_twips),
            Self::Custom {
                width_twips,
                height_twips,
            } => (width_twips, height_twips),
        };
        if width_twips == 0 || height_twips == 0 {
            return None;
        }
        Some(SheetSize {
            width_pt: f64::from(width_twips) / TWIPS_PER_PT,
            height_pt: f64::from(height_twips) / TWIPS_PER_PT,
        })
    }

    #[must_use]
    pub fn to_sheet_size_for_imposition(self, imposition: ImpositionChoice) -> Option<SheetSize> {
        let sz = self.to_sheet_size()?;
        match imposition {
            ImpositionChoice::NUp2
            | ImpositionChoice::NUp6
            | ImpositionChoice::BookletLeft
            | ImpositionChoice::BookletRight => Some(SheetSize {
                width_pt: sz.height_pt,
                height_pt: sz.width_pt,
            }),
            ImpositionChoice::Single
            | ImpositionChoice::NUp4
            | ImpositionChoice::NUp9
            | ImpositionChoice::NUp16 => Some(sz),
        }
    }
}

#[derive(Debug, Clone)]
pub struct PrintDialogState {
    pub source_pages: Vec<PageDisplayList>,
    pub range_all: bool,
    pub page_range_text: String,
    pub parity: PrintParity,
    pub copies_text: String,
    pub collate: bool,
    pub imposition: ImpositionChoice,
    pub sheet_size: SheetSizeChoice,
    pub measurement_system: MeasurementSystem,
    pub printers: Vec<PrinterCapabilityInfo>,
    pub selected_printer_index: usize,
    pub selected_tray: Option<String>,
    pub is_discovering_printers: bool,
    pub printer_discovery_generation: u64,
    pub duplex: DuplexMode,
    pub color_mode: PrintColorMode,
    pub comments_mode: PrintCommentsMode,
    pub printable_comments: Vec<PrintableCommentItem>,
    pub fonts: Arc<FontRegistry>,
    pub plan_indices: Vec<usize>,
    pub imposed_pages: Vec<PageDisplayList>,
    pub preview_sheet_index: usize,
    pub preview_generation: u64,
    pub preview_image: Option<Arc<RenderImage>>,
    pub is_rendering_preview: bool,
    pub is_printing: bool,
    pub validation_error: Option<String>,
    pub status_message: Option<String>,
}

impl Default for PrintDialogState {
    fn default() -> Self {
        Self {
            source_pages: Vec::new(),
            range_all: true,
            page_range_text: String::new(),
            parity: PrintParity::All,
            copies_text: "1".to_owned(),
            collate: true,
            imposition: ImpositionChoice::Single,
            sheet_size: SheetSizeChoice::LETTER,
            measurement_system: MeasurementSystem::Metric,
            printers: default_printer_list(),
            selected_printer_index: 0,
            selected_tray: Some("Auto".to_owned()),
            is_discovering_printers: false,
            printer_discovery_generation: 0,
            duplex: DuplexMode::Simplex,
            color_mode: PrintColorMode::Color,
            comments_mode: PrintCommentsMode::None,
            printable_comments: Vec::new(),
            fonts: Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)),
            plan_indices: Vec::new(),
            imposed_pages: Vec::new(),
            preview_sheet_index: 0,
            preview_generation: 0,
            preview_image: None,
            is_rendering_preview: false,
            is_printing: false,
            validation_error: None,
            status_message: None,
        }
    }
}

impl PrintDialogState {
    #[must_use]
    pub fn new(pages: &[PageDisplayList], cat: &Catalog) -> Self {
        let mut st = Self {
            source_pages: pages.to_vec(),
            ..Self::default()
        };
        st.rebuild_plan_and_imposed(cat);
        st
    }

    #[must_use]
    pub fn from_session(session: &mut EditorSession, cat: &Catalog) -> Self {
        Self::from_session_with_system(
            session,
            MeasurementSystem::from_locale(session.locale()),
            cat,
        )
    }

    #[must_use]
    pub fn from_session_with_system(
        session: &mut EditorSession,
        measurement_system: MeasurementSystem,
        cat: &Catalog,
    ) -> Self {
        let lists = paint_clean_source_pages(session);
        let comments = collect_printable_comments(session);
        let fonts = Arc::clone(session.fonts_arc());
        let printers = default_printer_list();
        let default_tray = printers
            .first()
            .and_then(|p| p.trays.first())
            .map(|t| t.id.clone());
        let sheet_size = detect_sheet_size_from_session(session);
        let mut st = Self {
            source_pages: lists,
            sheet_size,
            measurement_system,
            printers,
            selected_printer_index: 0,
            selected_tray: default_tray,
            is_discovering_printers: true,
            printable_comments: comments,
            fonts,
            ..Self::default()
        };
        st.rebuild_plan_and_imposed(cat);
        st
    }

    /// Applies asynchronously discovered printers when `generation` matches the current discovery
    /// generation, returning `true` when state changed.
    pub fn apply_discovered_printers(
        &mut self,
        generation: u64,
        discovered: Vec<PrinterCapabilityInfo>,
    ) -> bool {
        if generation != self.printer_discovery_generation {
            return false;
        }
        self.is_discovering_printers = false;
        if discovered.is_empty() {
            return true;
        }
        let prev_name = self
            .selected_printer()
            .map(|p| p.name.clone())
            .filter(|n| n != "System Default");
        self.printers = discovered;
        let next_idx = prev_name
            .as_deref()
            .and_then(|name| self.printers.iter().position(|p| p.name == name))
            .or_else(|| self.printers.iter().position(|p| p.is_default))
            .unwrap_or(0);
        select_print_dialog_printer(self, next_idx);
        true
    }

    /// Returns the currently selected printer capability record, if available.
    #[must_use]
    pub fn selected_printer(&self) -> Option<&PrinterCapabilityInfo> {
        self.printers.get(self.selected_printer_index)
    }

    /// Returns the available paper trays for the currently selected printer.
    #[must_use]
    pub fn active_printer_trays(&self) -> &[PaperTrayInfo] {
        self.selected_printer()
            .map(|p| p.trays.as_slice())
            .unwrap_or(&[])
    }

    #[must_use]
    pub fn imposed_sheet_count(&self) -> usize {
        self.imposed_pages.len()
    }

    pub fn replace_preview_image(
        &mut self,
        next: Option<Arc<RenderImage>>,
        drops: &mut Vec<Arc<RenderImage>>,
    ) {
        if let Some(prev) = self.preview_image.take() {
            drops.push(prev);
        }
        self.preview_image = next;
    }

    pub fn build_pipeline_config(&self, cat: &Catalog) -> Result<PrintPipelineConfig, String> {
        let max_copies = usize::try_from(MAX_COPIES).unwrap_or(999);
        let copies = parse_bounded_usize(&self.copies_text, 1, max_copies, cat)?;
        let copies_u32 =
            u32::try_from(copies).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
        let range_spec = if self.range_all {
            None
        } else {
            Some(self.page_range_text.trim().to_owned())
        };
        let job = PrintJobConfig {
            range_spec,
            parity: self.parity,
            copies: copies_u32,
            collate: self.collate,
        };
        Ok(PrintPipelineConfig {
            job,
            imposition: self.imposition.to_mode(),
            sheet_size: self
                .sheet_size
                .to_sheet_size_for_imposition(self.imposition),
            printer_name: self.selected_printer().map(|p| p.name.clone()),
            tray: self.selected_tray.clone(),
            duplex: self.duplex,
            color_mode: self.color_mode,
            comments_mode: self.comments_mode,
        })
    }

    pub fn rebuild_plan_and_imposed(&mut self, cat: &Catalog) {
        self.validation_error = None;
        if self.source_pages.is_empty() {
            self.plan_indices.clear();
            self.imposed_pages.clear();
            self.preview_sheet_index = 0;
            return;
        }
        let range_spec = if self.range_all {
            None
        } else {
            Some(self.page_range_text.trim().to_owned())
        };
        let single_job = PrintJobConfig {
            range_spec,
            parity: self.parity,
            copies: 1,
            collate: self.collate,
        };
        let plan = match build_print_plan(&single_job, self.source_pages.len()) {
            Ok(p) => p,
            Err(err) => {
                self.plan_indices.clear();
                self.imposed_pages.clear();
                self.validation_error = Some(err.to_string());
                return;
            }
        };
        let imposed = match self.build_preview_imposed_pages(&single_job, &plan) {
            Ok(sheets) => sheets,
            Err(err) => {
                self.plan_indices.clear();
                self.imposed_pages.clear();
                self.validation_error = Some(err.to_string());
                return;
            }
        };
        self.plan_indices = plan;
        self.imposed_pages = imposed;
        if !self.imposed_pages.is_empty() {
            self.preview_sheet_index = self.preview_sheet_index.min(self.imposed_pages.len() - 1);
        } else {
            self.preview_sheet_index = 0;
        }
        if let Err(err) = self.build_pipeline_config(cat) {
            self.validation_error = Some(err);
        }
    }

    fn build_preview_imposed_pages(
        &self,
        single_job: &PrintJobConfig,
        plan: &[usize],
    ) -> Result<Vec<PageDisplayList>, PrintError> {
        let sheet_size = self
            .sheet_size
            .to_sheet_size_for_imposition(self.imposition);
        let needs_comments =
            self.comments_mode != PrintCommentsMode::None && !self.printable_comments.is_empty();
        let needs_color = self.color_mode != PrintColorMode::Color;

        if !needs_comments && !needs_color {
            return impose_display_lists(
                &self.source_pages,
                plan,
                self.imposition.to_mode(),
                sheet_size,
            );
        }

        let (selected_pages, mapped_comments) = remap_pages_and_comments_for_plan(
            &self.source_pages,
            &self.printable_comments,
            single_job,
            plan,
        );
        let with_comments = if needs_comments && !mapped_comments.is_empty() {
            apply_print_comments_mode(
                &selected_pages,
                &mapped_comments,
                self.comments_mode,
                &self.fonts,
            )
        } else {
            selected_pages
        };
        let prepared = if needs_color {
            apply_print_color_mode(&with_comments, self.color_mode)
        } else {
            with_comments
        };
        let identity: Vec<usize> = (0..prepared.len()).collect();
        impose_display_lists(&prepared, &identity, self.imposition.to_mode(), sheet_size)
    }

    /// Validates `copies_text` (and active page range) without invalidating imposed sheets or preview textures.
    pub fn validate_copies_input(&mut self, cat: &Catalog) {
        if self.source_pages.is_empty() {
            self.validation_error = self.build_pipeline_config(cat).err();
            return;
        }
        let range_spec = if self.range_all {
            None
        } else {
            Some(self.page_range_text.trim().to_owned())
        };
        let single_job = PrintJobConfig {
            range_spec,
            parity: self.parity,
            copies: 1,
            collate: self.collate,
        };
        if let Err(err) = build_print_plan(&single_job, self.source_pages.len()) {
            self.validation_error = Some(err.to_string());
            return;
        }
        self.validation_error = self.build_pipeline_config(cat).err();
    }

    pub fn check_print_sandbox(sandbox: &PathSandbox) -> Result<(), String> {
        if !sandbox.is_confined() {
            return Ok(());
        }
        let probe = std::env::temp_dir()
            .join("rust-docx-print")
            .join("sandbox-probe.pdf");
        sandbox
            .resolve_write_path(&probe)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// Paints clean document pages (without proofing squiggles) honoring the active markup view
/// mode and comment-highlight filter in `session`.
#[must_use]
pub fn paint_clean_source_pages(session: &mut EditorSession) -> Vec<PageDisplayList> {
    let Ok(layout) = session.ensure_print_layout_arc() else {
        return Vec::new();
    };
    let opts = PaintOptions {
        include_proofing_squiggles: false,
        include_selection_highlights: Vec::new(),
        paper_color: Rgba8::WHITE,
        markup_mode: session.markup_mode(),
        show_comment_highlights: session.markup_filter().show_comments,
        active_comment_id: None,
        show_formatting_marks: false,
        dark_canvas: false,
        visual_aids: rocx_paint_ir::VisualAidPaintConfig::default(),
        ..PaintOptions::default()
    };
    paint_document_layout_with_semantics(&layout, session.package(), session.fonts(), &opts)
        .map(|(lists, _)| lists)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
