//! Native PDF-backed Print Dialog model, imposition preview planner, and async OS print dispatcher.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Corners, IntoElement as _, ParentElement as _, RenderImage, Styled as _,
    WeakEntity, canvas, div, px,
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
    form_row, info_banner, input_control, option_pill, parse_bounded_usize,
    radio_horizontal_for_narrow_pane, render_checkbox_line, render_dropdown_index_selector,
    render_dropdown_selector, render_radio_selector, render_radio_selector_with_disabled,
    section_heading,
};

const TWIPS_PER_PT: f64 = 20.0;

const PREVIEW_MAX_WIDTH_PX: u32 = 340;
const PREVIEW_MAX_HEIGHT_PX: u32 = 440;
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

const fn bytes_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

const fn find_paper_format_const(id: &str) -> &'static PaperFormatSpec {
    let mut i = 0;
    while i < PAPER_FORMATS.len() {
        if bytes_eq(PAPER_FORMATS[i].id.as_bytes(), id.as_bytes()) {
            return &PAPER_FORMATS[i];
        }
        i += 1;
    }
    &PAPER_FORMATS[0]
}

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

fn detect_sheet_size_from_session(session: &EditorSession) -> SheetSizeChoice {
    let pkg = session.package();
    if let Some(sect_el) = find_body_sect_pr(&pkg.main_part().root)
        && let Some(pg_sz) = find_wml_child(sect_el, "pgSz")
        && let (Some(w_tw), Some(h_tw)) = (parse_attr_i32(pg_sz, "w"), parse_attr_i32(pg_sz, "h"))
        && w_tw > 0
        && h_tw > 0
    {
        let id = detect_paper_format_id(w_tw, h_tw);
        if let Some(spec) = paper_format_by_id(id) {
            return SheetSizeChoice::Preset(spec);
        }
        return SheetSizeChoice::Custom {
            width_twips: w_tw.min(h_tw) as u32,
            height_twips: w_tw.max(h_tw) as u32,
        };
    }
    let proofing_lang = resolve_caret_formatting(session).proofing_lang;
    let lang_tag = proofing_lang
        .as_deref()
        .unwrap_or_else(|| session.locale().bcp47_tag());
    SheetSizeChoice::from_preset_id(default_paper_format_id_for_lang(lang_tag))
}

pub(crate) fn print_sheet_dropdown_options(
    selected: SheetSizeChoice,
    unit: LengthUnit,
    cat: &Catalog,
) -> (Vec<SheetSizeChoice>, Vec<String>, usize) {
    let mut choices = Vec::with_capacity(PAPER_FORMATS.len() + 1);
    let mut labels = Vec::with_capacity(PAPER_FORMATS.len() + 1);
    for spec in PAPER_FORMATS {
        choices.push(SheetSizeChoice::Preset(spec));
        labels.push(paper_format_option_label(spec, unit, cat));
    }
    if let SheetSizeChoice::Custom {
        width_twips,
        height_twips,
    } = selected
    {
        choices.push(selected);
        let custom_label = cat.translate("dialogs.pageSetup.custom");
        let w_str = format_length(f64::from(width_twips) / TWIPS_PER_PT, unit);
        let h_str = format_length(f64::from(height_twips) / TWIPS_PER_PT, unit);
        labels.push(format!("{custom_label} ({w_str} × {h_str})"));
    }
    let selected_idx = choices.iter().position(|c| *c == selected).unwrap_or(0);
    (choices, labels, selected_idx)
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

fn default_printer_list() -> Vec<PrinterCapabilityInfo> {
    vec![PrinterCapabilityInfo {
        name: "System Default".to_owned(),
        is_default: true,
        supports_duplex: true,
        supports_color: true,
        trays: vec![PaperTrayInfo {
            id: "Auto".to_owned(),
            display_name: "Auto".to_owned(),
        }],
    }]
}

fn collect_printable_comments(session: &mut EditorSession) -> Vec<PrintableCommentItem> {
    let layout = session.ensure_print_layout_arc().ok();
    let threads =
        CommentService::list_threads(session.package(), layout.as_deref()).unwrap_or_default();
    let mut items = Vec::new();
    for thread in threads {
        let page_index = thread.anchor_page.unwrap_or(0);
        let anchor_y_pt = thread.anchor_y_pt.unwrap_or(72.0);
        items.push(PrintableCommentItem {
            index: items.len() + 1,
            page_index,
            anchor_y_pt,
            author: thread.root.author,
            timestamp: thread.root.date.unwrap_or_default(),
            text: thread.root.text,
            resolved: thread.done,
        });
        for reply in thread.replies {
            items.push(PrintableCommentItem {
                index: items.len() + 1,
                page_index,
                anchor_y_pt,
                author: reply.author,
                timestamp: reply.date.unwrap_or_default(),
                text: reply.text,
                resolved: thread.done,
            });
        }
    }
    items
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

#[must_use]
pub fn rasterize_print_preview_sheet(
    sheet: &PageDisplayList,
    fonts: &FontRegistry,
) -> Option<Arc<RenderImage>> {
    let w_pt = sheet.width_pt.max(1.0);
    let h_pt = sheet.height_pt.max(1.0);
    let sx = f64::from(PREVIEW_MAX_WIDTH_PX) / w_pt;
    let sy = f64::from(PREVIEW_MAX_HEIGHT_PX) / h_pt;
    let scale = sx.min(sy).clamp(0.1, 2.0);
    let width_px = (w_pt * scale).round().clamp(16.0, 1200.0) as u32;
    let height_px = (h_pt * scale).round().clamp(16.0, 1600.0) as u32;
    let req = TileRequest {
        scale_factor: scale,
        origin_px: (0, 0),
        width_px,
        height_px,
    };
    let tile = rasterize_page_tile(sheet, &req, &FontRegistryGlyphProvider(fonts)).ok()?;
    rgba_tile_into_render_image(tile).ok()
}

pub fn execute_print_submission_sync(
    pages: &[PageDisplayList],
    fonts: &FontRegistry,
    cfg: &PrintPipelineConfig,
    job_title: &str,
) -> Result<String, String> {
    execute_print_submission_with_comments_sync(pages, &[], fonts, cfg, job_title)
}

pub fn execute_print_submission_with_comments_sync(
    pages: &[PageDisplayList],
    comments: &[PrintableCommentItem],
    fonts: &FontRegistry,
    cfg: &PrintPipelineConfig,
    job_title: &str,
) -> Result<String, String> {
    let bytes =
        build_print_pdf_with_comments(pages, comments, fonts, cfg).map_err(|e| e.to_string())?;
    let staged =
        submit_pdf_to_os_print_with_options(&bytes, job_title, cfg).map_err(|e| e.to_string())?;
    Ok(staged.to_string_lossy().into_owned())
}

fn remap_pages_and_comments_for_plan(
    pages: &[PageDisplayList],
    comments: &[PrintableCommentItem],
    single_job: &PrintJobConfig,
    plan: &[usize],
) -> (Vec<PageDisplayList>, Vec<PrintableCommentItem>) {
    let selected_pages: Vec<PageDisplayList> = plan
        .iter()
        .enumerate()
        .map(|(new_idx, &old_idx)| {
            let mut cloned = pages[old_idx].clone();
            cloned.page_index = new_idx;
            cloned
        })
        .collect();
    if single_job.range_spec.is_none() && single_job.parity == PrintParity::All {
        return (selected_pages, comments.to_vec());
    }
    let mut page_map: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (new_idx, &old_idx) in plan.iter().enumerate() {
        page_map.entry(old_idx).or_default().push(new_idx);
    }
    let mut remapped = Vec::new();
    for item in comments {
        if let Some(new_indices) = page_map.get(&item.page_index) {
            for &new_idx in new_indices {
                let mut cloned = item.clone();
                cloned.page_index = new_idx;
                remapped.push(cloned);
            }
        }
    }
    (selected_pages, remapped)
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

pub(super) fn build_print_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.print;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.extend(info_banner(st.status_message.as_deref(), cx));

    let left_controls = build_print_left_controls(ws, weak.clone(), cat, cx);
    let right_preview = build_print_preview_pane(st, weak.clone(), cat, cx);
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .min_h(px(0.0))
            .gap_4()
            .items_start()
            .w_full()
            .child(left_controls)
            .child(right_preview)
            .into_any_element(),
    );

    let w_print = weak.clone();
    let w_cancel = weak;
    let can_print =
        st.validation_error.is_none() && !st.imposed_pages.is_empty() && !st.is_printing;
    let print_lbl = if st.is_printing {
        cat.translate("print.printing")
    } else {
        cat.translate("print.submitPrint")
    };
    let footer = h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            super::option_pill_with_mnemonic(
                "pr-cancel",
                Some('C'),
                &cat.translate("common.cancel"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
            }),
        )
        .child({
            let btn = super::option_pill_with_icon_and_mnemonic(
                "pr-submit",
                IconName::Printer,
                Some('P'),
                &print_lbl,
                true,
                cx,
            );
            if can_print {
                btn.on_click(move |_, _, app| {
                    let _ = w_print.update(app, |view, cx| {
                        view.trigger_async_print_submit(cx);
                    });
                })
            } else {
                btn
            }
        })
        .into_any_element();
    (body, footer)
}

fn build_print_left_controls(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.print;
    let host = &ws.dialog_host;

    let w_range = weak.clone();
    let range_opts = [
        (true, cat.translate("print.allPages")),
        (false, cat.translate("dialogs.pageSetup.custom")),
    ];
    let range_mode = render_radio_selector(
        "pr-range-radio",
        &range_opts,
        st.range_all,
        radio_horizontal_for_narrow_pane(range_opts.len()),
        move |range_all, window, app| {
            let _ = w_range.update(app, |view, cx| {
                view.dialog_host.print.range_all = range_all;
                if !range_all
                    && view.dialog_host.print.page_range_text.trim().is_empty()
                    && !view.dialog_host.print.source_pages.is_empty()
                {
                    let default_rng = format!("1-{}", view.dialog_host.print.source_pages.len());
                    view.dialog_host.print.page_range_text = default_rng.clone();
                    view.dialog_host
                        .set_input_text("print.range", &default_rng, window, cx);
                }
                view.refresh_print_dialog_preview(window, cx);
            });
        },
        cx,
    );

    let parities = [
        (PrintParity::All, cat.translate("print.allPages")),
        (PrintParity::OddOnly, cat.translate("print.oddOnly")),
        (PrintParity::EvenOnly, cat.translate("print.evenOnly")),
    ];
    let w_par = weak.clone();
    let par_row = render_radio_selector(
        "pr-parity-radio",
        &parities,
        st.parity,
        radio_horizontal_for_narrow_pane(parities.len()),
        move |par, window, app| {
            let _ = w_par.update(app, |view, cx| {
                view.dialog_host.print.parity = par;
                view.refresh_print_dialog_preview(window, cx);
            });
        },
        cx,
    );

    let imps = [
        (
            ImpositionChoice::Single,
            cat.translate("print.normalSingle"),
        ),
        (ImpositionChoice::NUp2, cat.translate("print.nupTwo")),
        (ImpositionChoice::NUp4, cat.translate("print.nupFour")),
        (ImpositionChoice::NUp6, cat.translate("print.nupSix")),
        (ImpositionChoice::NUp9, cat.translate("print.nupNine")),
        (ImpositionChoice::NUp16, cat.translate("print.nupSixteen")),
        (
            ImpositionChoice::BookletLeft,
            cat.translate("print.bookletLeft"),
        ),
        (
            ImpositionChoice::BookletRight,
            cat.translate("print.bookletRight"),
        ),
    ];
    let w_imp = weak.clone();
    let imp_row = render_dropdown_selector(
        "pr-nup-dd",
        &imps,
        st.imposition,
        200.0,
        move |choice, window, app| {
            let _ = w_imp.update(app, |view, cx| {
                view.dialog_host.print.imposition = choice;
                view.dialog_host.print.preview_sheet_index = 0;
                view.refresh_print_dialog_preview(window, cx);
            });
        },
        cx,
    );

    let (sheet_choices, sheet_labels, selected_sheet_idx) = print_sheet_dropdown_options(
        st.sheet_size,
        st.measurement_system.default_length_unit(),
        cat,
    );
    let w_sh = weak.clone();
    let sh_row = render_dropdown_index_selector(
        "pr-sheet-dd",
        &sheet_labels,
        Some(selected_sheet_idx),
        220.0,
        move |idx, window, app| {
            if let Some(&choice) = sheet_choices.get(idx) {
                let _ = w_sh.update(app, |view, cx| {
                    view.dialog_host.print.sheet_size = choice;
                    view.refresh_print_dialog_preview(window, cx);
                });
            }
        },
        cx,
    );

    let w_col = weak.clone();
    let hw_controls = build_print_hardware_controls(st, weak.clone(), cat, cx);
    v_flex()
        .w(px(410.0))
        .h_full()
        .min_h(px(0.0))
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_2p5()
        .child(hw_controls)
        .child(form_grid_pair(
            form_row(
                cat.translate("print.copies"),
                super::steppers_previews::wrap_numeric_input_with_scroll(
                    weak.clone(),
                    host,
                    "print.copies",
                    Some(85.0),
                    super::steppers_previews::StepperValueKind::Integer {
                        step: 1,
                        min: 1,
                        max: 999,
                    },
                    crate::measurement::MeasurementSystem::Metric,
                ),
                cx,
            ),
            render_checkbox_line(
                "pr-collate",
                cat.translate("print.collate"),
                st.collate,
                move |v, _, app| {
                    let _ = w_col.update(app, |view, cx| {
                        view.dialog_host.print.collate = *v;
                        cx.notify();
                    });
                },
            ),
            cx,
        ))
        .child(form_row(cat.translate("print.pageRange"), range_mode, cx))
        .child(input_control(host, "print.range", 240.0))
        .child(form_row(cat.translate("print.pageParity"), par_row, cx))
        .child(form_row(cat.translate("print.nup"), imp_row, cx))
        .child(form_row(cat.translate("print.paperSize"), sh_row, cx))
        .into_any_element()
}

fn build_print_hardware_controls(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let printer_row = build_printer_selector_row(st, weak.clone(), cat, cx);
    let tray_row = build_tray_selector_row(st, weak.clone(), cat, cx);
    let duplex_row = build_duplex_selector_row(st, weak.clone(), cat, cx);
    let color_row = build_color_selector_row(st, weak.clone(), cat, cx);
    let comments_row = build_comments_selector_row(st, weak, cat, cx);

    v_flex()
        .gap_2p5()
        .child(form_row(
            cat.translate("dialogs.print.printer"),
            printer_row,
            cx,
        ))
        .child(form_row(cat.translate("dialogs.print.tray"), tray_row, cx))
        .child(form_row(
            cat.translate("dialogs.print.duplex"),
            duplex_row,
            cx,
        ))
        .child(form_row(
            cat.translate("dialogs.print.colorMode"),
            color_row,
            cx,
        ))
        .child(form_row(
            cat.translate("dialogs.print.commentsMode"),
            comments_row,
            cx,
        ))
        .into_any_element()
}

fn build_printer_selector_row(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let labels: Vec<String> = st
        .printers
        .iter()
        .map(|printer| {
            if printer.name == "System Default" {
                cat.translate("dialogs.print.systemDefault")
            } else {
                printer.name.clone()
            }
        })
        .collect();
    let selected_idx = st
        .printers
        .get(st.selected_printer_index)
        .map(|_| st.selected_printer_index);
    render_dropdown_index_selector(
        "pr-printer-dd",
        &labels,
        selected_idx,
        220.0,
        move |idx, window, app| {
            let _ = weak.update(app, |view, cx| {
                select_print_dialog_printer(&mut view.dialog_host.print, idx);
                view.refresh_print_dialog_preview(window, cx);
            });
        },
        cx,
    )
}

fn select_print_dialog_printer(st: &mut PrintDialogState, idx: usize) {
    let Some(printer) = st.printers.get(idx).cloned() else {
        return;
    };
    st.selected_printer_index = idx;
    st.selected_tray = printer.trays.first().map(|t| t.id.clone());
    if !printer.supports_duplex {
        st.duplex = DuplexMode::Simplex;
    }
    if !printer.supports_color && st.color_mode == PrintColorMode::Color {
        st.color_mode = PrintColorMode::Grayscale;
    }
}

fn build_tray_selector_row(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let trays = st.active_printer_trays();
    if trays.is_empty() {
        let fallback = [cat.translate("dialogs.print.trayAuto")];
        return render_dropdown_index_selector(
            "pr-tray-dd",
            &fallback,
            Some(0),
            180.0,
            |_, _, _| {},
            cx,
        );
    }
    let tray_ids: Vec<String> = trays.iter().map(|t| t.id.clone()).collect();
    let labels: Vec<String> = trays
        .iter()
        .map(|tray| {
            if tray.id == "Auto" && tray.display_name == "Auto" {
                cat.translate("dialogs.print.trayAuto")
            } else {
                tray.display_name.clone()
            }
        })
        .collect();
    let selected_idx = st
        .selected_tray
        .as_deref()
        .and_then(|sel| tray_ids.iter().position(|id| id == sel));
    render_dropdown_index_selector(
        "pr-tray-dd",
        &labels,
        selected_idx,
        180.0,
        move |idx, _, app| {
            if let Some(tray_id) = tray_ids.get(idx) {
                let _ = weak.update(app, |view, cx| {
                    view.dialog_host.print.selected_tray = Some(tray_id.clone());
                    cx.notify();
                });
            }
        },
        cx,
    )
}

fn build_duplex_selector_row(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let supports_duplex = st.selected_printer().is_none_or(|p| p.supports_duplex);
    let options = [
        (
            DuplexMode::Simplex,
            cat.translate("dialogs.print.duplexSimplex"),
        ),
        (
            DuplexMode::LongEdge,
            cat.translate("dialogs.print.duplexLongEdge"),
        ),
        (
            DuplexMode::ShortEdge,
            cat.translate("dialogs.print.duplexShortEdge"),
        ),
    ];
    let disabled = [false, !supports_duplex, !supports_duplex];
    render_radio_selector_with_disabled(
        "pr-duplex-radio",
        &options,
        st.duplex,
        radio_horizontal_for_narrow_pane(options.len()),
        &disabled,
        move |mode, _, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.print.duplex = mode;
                cx.notify();
            });
        },
        cx,
    )
}

fn build_color_selector_row(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let supports_color = st.selected_printer().is_none_or(|p| p.supports_color);
    let options = [
        (
            PrintColorMode::Color,
            cat.translate("dialogs.print.colorColor"),
        ),
        (
            PrintColorMode::Grayscale,
            cat.translate("dialogs.print.colorGrayscale"),
        ),
        (
            PrintColorMode::BlackTextOnly,
            cat.translate("dialogs.print.colorBlackText"),
        ),
    ];
    let disabled = [!supports_color, false, false];
    render_radio_selector_with_disabled(
        "pr-color-radio",
        &options,
        st.color_mode,
        radio_horizontal_for_narrow_pane(options.len()),
        &disabled,
        move |mode, window, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.print.color_mode = mode;
                view.refresh_print_dialog_preview(window, cx);
            });
        },
        cx,
    )
}

fn build_comments_selector_row(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let options = [
        (
            PrintCommentsMode::None,
            cat.translate("dialogs.print.commentsNone"),
        ),
        (
            PrintCommentsMode::InMargins,
            cat.translate("dialogs.print.commentsInMargins"),
        ),
        (
            PrintCommentsMode::EndOfPage,
            cat.translate("dialogs.print.commentsEndOfPage"),
        ),
        (
            PrintCommentsMode::EndOfDocument,
            cat.translate("dialogs.print.commentsEndOfDocument"),
        ),
    ];
    render_dropdown_selector(
        "pr-comments-dd",
        &options,
        st.comments_mode,
        180.0,
        move |mode, window, app| {
            let _ = weak.update(app, |view, cx| {
                view.dialog_host.print.comments_mode = mode;
                view.dialog_host.print.preview_sheet_index = 0;
                view.refresh_print_dialog_preview(window, cx);
            });
        },
        cx,
    )
}

/// Fits `(sheet_width_pt, sheet_height_pt)` into `(max_width_px, max_height_px)` preserving aspect ratio.
#[must_use]
pub fn fit_print_preview_sheet_size(
    sheet_width_pt: f64,
    sheet_height_pt: f64,
    max_width_px: f32,
    max_height_px: f32,
) -> (f32, f32) {
    let w = if sheet_width_pt.is_finite() && sheet_width_pt > 0.0 {
        sheet_width_pt
    } else {
        612.0
    };
    let h = if sheet_height_pt.is_finite() && sheet_height_pt > 0.0 {
        sheet_height_pt
    } else {
        792.0
    };
    let max_w = f64::from(max_width_px.max(1.0));
    let max_h = f64::from(max_height_px.max(1.0));
    let scale = (max_w / w).min(max_h / h);
    let fitted_w = (w * scale).clamp(1.0, max_w) as f32;
    let fitted_h = (h * scale).clamp(1.0, max_h) as f32;
    (fitted_w, fitted_h)
}

/// Computes proportional preview container `(width_px, height_px)` for the active sheet inside `280x360`.
#[must_use]
pub fn print_preview_box_dimensions(st: &PrintDialogState) -> Option<(f32, f32)> {
    let sheet = st.imposed_pages.get(st.preview_sheet_index);
    let (w_pt, h_pt) = if let Some(s) = sheet {
        (s.width_pt, s.height_pt)
    } else {
        let img = st.preview_image.as_ref()?;
        let px_size = img.size(0);
        (
            f64::from(px_size.width.0.max(1)),
            f64::from(px_size.height.0.max(1)),
        )
    };
    Some(fit_print_preview_sheet_size(
        w_pt,
        h_pt,
        PRINT_PREVIEW_BOX_MAX_W_PX,
        PRINT_PREVIEW_BOX_MAX_H_PX,
    ))
}

fn build_print_preview_pane(
    st: &PrintDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let total = st.imposed_sheet_count();
    let cur = if total == 0 {
        0
    } else {
        st.preview_sheet_index + 1
    };
    let sheet_lbl = fmt_key(
        cat,
        "print.previewSheet",
        &[("current", &cur.to_string()), ("total", &total.to_string())],
    );
    let w_prev = weak.clone();
    let w_next = weak;

    let preview_box = if let Some(img) = st.preview_image.clone() {
        let (fit_w, fit_h) = print_preview_box_dimensions(st)
            .unwrap_or((PRINT_PREVIEW_BOX_MAX_W_PX, PRINT_PREVIEW_BOX_MAX_H_PX));
        div()
            .w(px(PRINT_PREVIEW_BOX_MAX_W_PX))
            .h(px(PRINT_PREVIEW_BOX_MAX_H_PX))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(fit_w))
                    .h(px(fit_h))
                    .border_1()
                    .border_color(cx.theme().border)
                    .bg(cx.theme().background)
                    .rounded_md()
                    .overflow_hidden()
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let _ = window.paint_image(
                                    bounds,
                                    bounds,
                                    Corners::default(),
                                    Arc::clone(&img),
                                    0,
                                    false,
                                );
                            },
                        )
                        .size_full(),
                    ),
            )
            .into_any_element()
    } else {
        let msg = if st.is_rendering_preview {
            cat.translate("print.renderingPreview")
        } else {
            cat.translate("print.noPreview")
        };
        div()
            .w(px(280.0))
            .h(px(360.0))
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(msg),
            )
            .into_any_element()
    };

    v_flex()
        .gap_2()
        .items_center()
        .child(section_heading(sheet_lbl, cx))
        .child(preview_box)
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .child(
                    option_pill("pr-sh-prev", "<", false, cx).on_click(move |_, window, app| {
                        let _ = w_prev.update(app, |view, cx| {
                            if view.dialog_host.print.preview_sheet_index > 0 {
                                view.dialog_host.print.preview_sheet_index -= 1;
                                view.schedule_print_preview_render(window, cx);
                            }
                        });
                    }),
                )
                .child(option_pill("pr-sh-next", ">", false, cx).on_click(
                    move |_, window, app| {
                        let _ = w_next.update(app, |view, cx| {
                            let max_idx = view
                                .dialog_host
                                .print
                                .imposed_sheet_count()
                                .saturating_sub(1);
                            if view.dialog_host.print.preview_sheet_index < max_idx {
                                view.dialog_host.print.preview_sheet_index += 1;
                                view.schedule_print_preview_render(window, cx);
                            }
                        });
                    },
                )),
        )
        .into_any_element()
}

pub(super) fn title_stem_from_path(path: Option<&Path>, cat: &Catalog) -> String {
    path.and_then(|p| p.file_stem())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| cat.translate("titleBar.untitled"))
}

#[cfg(test)]
mod tests;
