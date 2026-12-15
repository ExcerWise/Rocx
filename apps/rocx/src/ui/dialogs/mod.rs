//! Modal dialog coordinator, persistent input/form hosts, and shared RTL dialog helpers.

pub mod color_picker;
pub mod compare_dialog;
pub mod compliance_dialog;
pub mod convert_master_dialog;
pub mod edition_action_dialog;
pub mod find_replace;
pub mod font_viewer;
pub mod formatting_dialogs;
pub mod languages_overview_dialog;
pub mod mail_merge_dialog;
pub mod master_template_dialog;
pub mod mnemonics;
pub mod multi_open_dialog;
pub mod onboarding_dialog;
pub mod print_dialog;
pub mod privacy_dialogs;
pub mod proofing_templates;
pub mod protect_dialog;
pub mod shell_dialogs;
pub mod steppers_previews;
pub mod style_dialogs;
pub mod style_format_editors;
pub mod update_dialog;

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Escape as InputEscape, Input, InputEvent, InputState};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AppContext as _, Bounds, Context, Entity, FocusHandle,
    Focusable, FontWeight, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _,
    Render, RenderImage, SharedString, Styled as _, Subscription, TitlebarOptions, WeakEntity,
    Window, WindowBounds, WindowOptions, div, point, px, size,
};
use rocx_commands::{CommandRequest, EditorSession};
use rocx_contracts::CommandId;
use rocx_i18n::{Catalog, catalog};
use serde_json::Value;

use crate::measurement::{
    LengthUnit, MeasurementSystem, eval_angle_deg, eval_integer_usize, eval_length_pt,
    eval_percent, eval_scalar, format_angle_deg, format_length, format_percent,
    split_measurement_list,
};
use crate::profile::{DialogWindowPlacement, DisplayWorkArea, RectF, resolve_dialog_window_bounds};
use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::lucide_15_icon;

pub(super) use crate::measurement::format_num_trim;

/// Persistent dialog state + input entity registry held across renders on [`AppWorkspaceView`].
#[derive(Default)]
pub(crate) struct DialogHost {
    pub(crate) mounted_dialog: ActiveDialog,
    pub(crate) pending_dialog_mount: Option<ActiveDialog>,
    pub(crate) dialog_mount_generation: u64,
    pub(crate) dialog_window_handle: Option<AnyWindowHandle>,
    pub(crate) workspace_window_handle: Option<AnyWindowHandle>,
    pub(crate) workspace_window_bounds: Option<Bounds<gpui_kit::Pixels>>,
    pub(crate) inputs: BTreeMap<&'static str, Entity<InputState>>,
    pub(crate) _subs: Vec<Subscription>,
    pub(crate) pending_gpu_drops: Vec<Arc<RenderImage>>,
    pub(crate) syncing_image_dimensions: bool,
    pub(crate) syncing_smartart_label: bool,
    pub(crate) syncing_equation_text: bool,
    pub(crate) syncing_barcode_fields: bool,
    pub(crate) pending_equation_id: Option<u64>,
    pub(crate) pending_equation_slot: Option<&'static str>,
    pub(crate) pending_media_ole_tab: Option<formatting_dialogs::MediaOleTab>,
    pub(crate) pending_paragraph_tab: Option<formatting_dialogs::ParagraphDialogTab>,
    pub(crate) pending_tab_stop_pt: Option<f64>,
    pub(crate) pending_content_control_insert: bool,
    pub(crate) pending_return_to_master_dialog: bool,
    pub(crate) pending_preserve_dialog: Option<ActiveDialog>,
    pub(crate) color_picker: color_picker::ColorPickerDialogState,
    pub(crate) table_pane_border_color_hex: String,
    pub(crate) table_pane_border_style: String,
    pub(crate) table_pane_cell_fill_hex: String,
    pub(crate) content_control: formatting_dialogs::ContentControlDialogState,
    pub(crate) font: formatting_dialogs::FontDialogState,
    pub(crate) paragraph: formatting_dialogs::ParagraphDialogState,
    pub(crate) tabs: formatting_dialogs::TabsDialogState,
    pub(crate) borders: formatting_dialogs::BordersShadingDialogState,
    pub(crate) drop_cap: formatting_dialogs::DropCapDialogState,
    pub(crate) line_numbers: formatting_dialogs::LineNumbersDialogState,
    pub(crate) multilevel_list: formatting_dialogs::MultilevelListDialogState,
    pub(crate) page_borders: formatting_dialogs::PageBordersDialogState,
    pub(crate) page_setup: formatting_dialogs::PageSetupDialogState,
    pub(crate) table_props: formatting_dialogs::TablePropertiesDialogState,
    pub(crate) insert_table: formatting_dialogs::InsertTableDialogState,
    pub(crate) insert_table_error: Option<String>,
    pub(crate) split_cell: formatting_dialogs::SplitCellDialogState,
    pub(crate) table_formula: formatting_dialogs::TableFormulaDialogState,
    pub(crate) table_sort: formatting_dialogs::TableSortDialogState,
    pub(crate) convert_text_table: formatting_dialogs::ConvertTextTableDialogState,
    pub(crate) image: formatting_dialogs::ImageDialogState,
    pub(crate) compress_image: formatting_dialogs::CompressImageDialogState,
    pub(crate) insert_shape: formatting_dialogs::InsertShapeDialogState,
    pub(crate) shape_properties: formatting_dialogs::ShapePropertiesDialogState,
    pub(crate) smart_art: formatting_dialogs::SmartArtDialogState,
    pub(crate) barcode: formatting_dialogs::BarcodeDialogState,
    pub(crate) media_ole: formatting_dialogs::MediaOleDialogState,
    pub(crate) hyperlink: formatting_dialogs::HyperlinkDialogState,
    pub(crate) bookmark: formatting_dialogs::BookmarkDialogState,
    pub(crate) caption: formatting_dialogs::CaptionDialogState,
    pub(crate) table_of_figures: formatting_dialogs::TableOfFiguresDialogState,
    pub(crate) cross_reference: formatting_dialogs::CrossReferenceDialogState,
    pub(crate) mark_index_entry: formatting_dialogs::MarkIndexEntryDialogState,
    pub(crate) mark_toc_entry: formatting_dialogs::MarkTocEntryDialogState,
    pub(crate) insert_index: formatting_dialogs::InsertIndexDialogState,
    pub(crate) manage_sources: formatting_dialogs::ManageSourcesDialogState,
    pub(crate) insert_citation: formatting_dialogs::InsertCitationDialogState,
    pub(crate) master_document: formatting_dialogs::MasterDocumentDialogState,
    pub(crate) master_apply_template: master_template_dialog::MasterApplyTemplateDialogState,
    pub(crate) convert_master_prompt: convert_master_dialog::ConvertToMasterPromptDialogState,
    pub(crate) convert_master: convert_master_dialog::ConvertToMasterDialogState,
    pub(crate) multi_open_prompt: multi_open_dialog::MultiOpenPromptDialogState,
    pub(crate) equation: formatting_dialogs::EquationDialogState,
    pub(crate) watermark: formatting_dialogs::WatermarkDialogState,
    pub(crate) paste_special: formatting_dialogs::PasteSpecialDialogState,
    pub(crate) find_replace: find_replace::FindReplaceDialogState,
    pub(crate) word_count: find_replace::WordCountDialogState,
    pub(crate) protect_document: protect_dialog::ProtectDocumentDialogState,
    pub(crate) new_style: style_dialogs::NewStyleDialogState,
    pub(crate) modify_style: style_dialogs::ModifyStyleDialogState,
    pub(crate) manage_styles: style_dialogs::ManageStylesDialogState,
    pub(crate) table_style: style_dialogs::TableStyleDialogState,
    pub(crate) spelling: proofing_templates::SpellingDialogState,
    pub(crate) compliance: compliance_dialog::ComplianceDialogState,
    pub(crate) compliance_correct: compliance_dialog::ComplianceCorrectDialogState,
    pub(crate) languages_overview: languages_overview_dialog::LanguagesOverviewDialogState,
    pub(crate) thesaurus: proofing_templates::ThesaurusDialogState,
    pub(crate) hyphenation: proofing_templates::HyphenationDialogState,
    pub(crate) language: proofing_templates::LanguageDialogState,
    pub(crate) templates: proofing_templates::TemplatesDialogState,
    pub(crate) print: print_dialog::PrintDialogState,
    pub(crate) compare: compare_dialog::CompareDialogState,
    pub(crate) compare_browse_target: Option<compare_dialog::CompareBrowseTarget>,
    pub(crate) merge: compare_dialog::MergeDialogState,
    pub(crate) merge_browse_target: Option<compare_dialog::MergeBrowseTarget>,
    pub(crate) privacy: privacy_dialogs::PrivacyInspectorDialogState,
    pub(crate) redaction: privacy_dialogs::RedactionDialogState,
    pub(crate) save_named_version: compare_dialog::SaveNamedVersionDialogState,
    pub(crate) settings: shell_dialogs::SettingsDialogState,
    pub(crate) onboarding: onboarding_dialog::OnboardingWizardDialogState,
    pub(crate) edition_action: edition_action_dialog::EditionActionDialogState,
    pub(crate) pending_settings_tab: Option<shell_dialogs::SettingsTab>,
    pub(crate) keyboard_recorder_focus: Option<gpui_kit::FocusHandle>,
    pub(crate) insert_symbol: shell_dialogs::InsertSymbolDialogState,
    pub(crate) symbol_grid_focus: Option<gpui_kit::FocusHandle>,
    pub(crate) go_to: shell_dialogs::GoToDialogState,
    pub(crate) go_to_last_target: shell_dialogs::GoToTargetKind,
    pub(crate) go_to_last_values: BTreeMap<shell_dialogs::GoToTargetKind, String>,
    pub(crate) document_properties: shell_dialogs::DocumentPropertiesDialogState,
    pub(crate) batch_export: shell_dialogs::BatchExportDialogState,
    pub(crate) import_notices: shell_dialogs::ImportNoticesDialogState,
    pub(crate) font_viewer: font_viewer::FontViewerDialogState,
    pub(crate) mail_merge: mail_merge_dialog::MailMergeDialogState,
    pub(crate) about: proofing_templates::AboutDialogState,
    pub(crate) update: update_dialog::UpdateDialogState,
}

impl DialogHost {
    pub(crate) fn should_mount_dialog(&self, target: ActiveDialog) -> bool {
        if target == ActiveDialog::None || self.pending_dialog_mount == Some(target) {
            return false;
        }
        target != self.mounted_dialog || self.dialog_window_handle.is_none()
    }

    pub(crate) fn begin_dialog_mount(&mut self, dialog: ActiveDialog) -> u64 {
        self.dialog_mount_generation = self.dialog_mount_generation.wrapping_add(1);
        self.pending_dialog_mount = Some(dialog);
        self.dialog_mount_generation
    }

    pub(crate) fn cancel_pending_dialog_mount(&mut self) {
        self.pending_dialog_mount = None;
        self.dialog_mount_generation = self.dialog_mount_generation.wrapping_add(1);
    }

    pub(crate) fn is_pending_mount_current(&self, dialog: ActiveDialog, generation: u64) -> bool {
        self.pending_dialog_mount == Some(dialog) && self.dialog_mount_generation == generation
    }

    pub(crate) fn finish_dialog_mount(
        &mut self,
        dialog: ActiveDialog,
        generation: u64,
        handle: AnyWindowHandle,
    ) -> bool {
        if !self.is_pending_mount_current(dialog, generation) {
            return false;
        }
        self.pending_dialog_mount = None;
        self.dialog_window_handle = Some(handle);
        true
    }

    pub(crate) fn fail_dialog_mount(&mut self, dialog: ActiveDialog, generation: u64) -> bool {
        if !self.is_pending_mount_current(dialog, generation) {
            return false;
        }
        self.pending_dialog_mount = None;
        self.mounted_dialog = ActiveDialog::None;
        true
    }

    pub(crate) fn set_input_text(
        &self,
        key: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(entity) = self.inputs.get(key) else {
            return;
        };
        if entity.read(cx).value().as_ref() == value {
            return;
        }
        entity.update(cx, |input, cx| {
            input.set_value(value.to_owned(), window, cx)
        });
    }

    pub(crate) fn sync_modify_style_inputs(&self, window: &mut Window, cx: &mut App) {
        let name = self.modify_style.name.clone();
        let size = self.modify_style.font_size_pt.clone();
        let before = self.modify_style.space_before_pt.clone();
        let after = self.modify_style.space_after_pt.clone();
        self.set_input_text("style.mod_name", &name, window, cx);
        self.set_input_text("style.mod_size", &size, window, cx);
        self.set_input_text("style.mod_before", &before, window, cx);
        self.set_input_text("style.mod_after", &after, window, cx);
    }

    pub(crate) fn sync_multilevel_inputs(&self, window: &mut Window, cx: &mut App) {
        let lvl_text = self.multilevel_list.lvl_text_input.clone();
        let start = self.multilevel_list.start_at_text.clone();
        let left = self.multilevel_list.left_indent_pt_text.clone();
        let hanging = self.multilevel_list.hanging_indent_pt_text.clone();
        let style_name = self.multilevel_list.list_style_name.clone();
        self.set_input_text("ml.lvl_text", &lvl_text, window, cx);
        self.set_input_text("ml.start", &start, window, cx);
        self.set_input_text("ml.left", &left, window, cx);
        self.set_input_text("ml.hanging", &hanging, window, cx);
        self.set_input_text("ml.style_name", &style_name, window, cx);
    }

    pub(crate) fn sync_table_style_inputs(&self, window: &mut Window, cx: &mut App) {
        let cell_fill = self.table_style.cell_fill_hex.clone();
        let tbl_fill = self.table_style.tbl_fill_hex.clone();
        let border_color = self.table_style.border_color_hex.clone();
        let text_color = self.table_style.text_color_hex.clone();
        let row_band = self.table_style.row_band_size_text.clone();
        let col_band = self.table_style.col_band_size_text.clone();
        let new_name = self.table_style.new_style_name.clone();
        self.set_input_text("tstyle.fill", &cell_fill, window, cx);
        self.set_input_text("tstyle.tbl_fill", &tbl_fill, window, cx);
        self.set_input_text("tstyle.border_color", &border_color, window, cx);
        self.set_input_text("tstyle.text_color", &text_color, window, cx);
        self.set_input_text("tstyle.row_band", &row_band, window, cx);
        self.set_input_text("tstyle.col_band", &col_band, window, cx);
        self.set_input_text("tstyle.new_name", &new_name, window, cx);
    }

    pub(crate) fn set_image_dimension_inputs(&mut self, window: &mut Window, cx: &mut App) {
        self.syncing_image_dimensions = true;
        let w = self.image.width_pt_text.clone();
        let h = self.image.height_pt_text.clone();
        self.set_input_text("image.width", &w, window, cx);
        self.set_input_text("image.height", &h, window, cx);
        self.syncing_image_dimensions = false;
    }

    pub(crate) fn set_paired_image_dimension(
        &mut self,
        key: &'static str,
        value: &str,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.syncing_image_dimensions = true;
        self.set_input_text(key, value, window, cx);
        self.syncing_image_dimensions = false;
    }

    pub(crate) fn take_pending_gpu_drops(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.pending_gpu_drops)
    }

    pub(crate) fn release_print_preview(&mut self) {
        self.print.preview_generation += 1;
        self.print.is_rendering_preview = false;
        let mut drops = std::mem::take(&mut self.pending_gpu_drops);
        self.print.replace_preview_image(None, &mut drops);
        self.pending_gpu_drops = drops;
    }

    pub(crate) fn sync_smartart_label_input(&mut self, window: &mut Window, cx: &mut App) {
        self.syncing_smartart_label = true;
        let label = self.smart_art.selected_label_text.clone();
        self.set_input_text("smartart.node_label", &label, window, cx);
        self.syncing_smartart_label = false;
    }

    pub(crate) fn release_smartart_preview(&mut self) {
        let mut drops = std::mem::take(&mut self.pending_gpu_drops);
        self.smart_art.replace_preview_image(None, &mut drops);
        self.pending_gpu_drops = drops;
    }

    pub(crate) fn sync_equation_text_input(&mut self, window: &mut Window, cx: &mut App) {
        self.syncing_equation_text = true;
        let text = self.equation.source_text.clone();
        self.set_input_text("equation.text", &text, window, cx);
        self.syncing_equation_text = false;
    }

    pub(crate) fn release_equation_preview(&mut self) {
        let mut drops = std::mem::take(&mut self.pending_gpu_drops);
        self.equation.replace_preview_image(None, &mut drops);
        self.pending_gpu_drops = drops;
    }

    pub(crate) fn sync_barcode_inputs(&mut self, window: &mut Window, cx: &mut App) {
        self.syncing_barcode_fields = true;
        let payload = self.barcode.payload.clone();
        let fg = self.barcode.fg_hex_text.clone();
        let bg = self.barcode.bg_hex_text.clone();
        let w = self.barcode.width_pt_text.clone();
        let h = self.barcode.height_pt_text.clone();
        self.set_input_text("barcode.payload", &payload, window, cx);
        self.set_input_text("barcode.fg_hex", &fg, window, cx);
        self.set_input_text("barcode.bg_hex", &bg, window, cx);
        self.set_input_text("barcode.width", &w, window, cx);
        self.set_input_text("barcode.height", &h, window, cx);
        self.syncing_barcode_fields = false;
    }

    pub(crate) fn release_barcode_preview(&mut self) {
        let mut drops = std::mem::take(&mut self.pending_gpu_drops);
        self.barcode.replace_preview_image(None, &mut drops);
        self.pending_gpu_drops = drops;
    }

    pub(crate) fn release_convert_master_previews(&mut self) {
        let mut drops = std::mem::take(&mut self.pending_gpu_drops);
        self.convert_master.clear_thumbnails(&mut drops);
        self.pending_gpu_drops = drops;
    }

    pub(crate) fn replace_print_state(&mut self, mut next: print_dialog::PrintDialogState) {
        self.release_print_preview();
        next.preview_generation = self.print.preview_generation;
        self.print = next;
    }

    pub(crate) fn apply_print_preview_result(
        &mut self,
        active_dialog: ActiveDialog,
        preview_gen: u64,
        rendered: Option<Arc<RenderImage>>,
    ) -> bool {
        if active_dialog == ActiveDialog::Print && self.print.preview_generation == preview_gen {
            self.print.is_rendering_preview = false;
            self.print
                .replace_preview_image(rendered, &mut self.pending_gpu_drops);
            true
        } else {
            if let Some(stale) = rendered {
                self.pending_gpu_drops.push(stale);
            }
            false
        }
    }
}

/// Width of vertical overlay scrollbar gutter reserved on inner bounded scrollable lists.
pub(super) const DIALOG_SCROLLBAR_GUTTER_PX: f32 = 18.0;

/// Stable settings persistence key for a dialog's multi-monitor screen placement.
#[must_use]
pub(crate) const fn dialog_persistence_key(dialog: &ActiveDialog) -> &'static str {
    match dialog {
        ActiveDialog::None => "none",
        ActiveDialog::Font => "font",
        ActiveDialog::Paragraph => "paragraph",
        ActiveDialog::Tabs => "tabs",
        ActiveDialog::BordersAndShading => "borders_and_shading",
        ActiveDialog::PageSetup => "page_setup",
        ActiveDialog::TableProperties => "table_properties",
        ActiveDialog::SplitCell => "split_cell",
        ActiveDialog::ImageProperties => "image_properties",
        ActiveDialog::ImageCrop => "image_crop",
        ActiveDialog::ImageResize => "image_resize",
        ActiveDialog::Hyperlink => "hyperlink",
        ActiveDialog::Bookmark => "bookmark",
        ActiveDialog::Equation => "equation",
        ActiveDialog::Watermark => "watermark",
        ActiveDialog::FindReplace { .. } => "find_replace",
        ActiveDialog::WordCount => "word_count",
        ActiveDialog::NewStyle => "new_style",
        ActiveDialog::ModifyStyle => "modify_style",
        ActiveDialog::ManageStyles => "manage_styles",
        ActiveDialog::TableStyle => "table_style",
        ActiveDialog::Spelling => "spelling",
        ActiveDialog::Compliance => "compliance",
        ActiveDialog::ComplianceCorrect => "compliance_correct",
        ActiveDialog::LanguagesOverview => "languages_overview",
        ActiveDialog::Language => "language",
        ActiveDialog::Print => "print",
        ActiveDialog::About => "about",
        ActiveDialog::RecoveryPrompt => "recovery_prompt",
        ActiveDialog::UnsavedChangesPrompt => "unsaved_changes_prompt",
        ActiveDialog::CompareDocuments => "compare_documents",
        ActiveDialog::SaveNamedVersion => "save_named_version",
        ActiveDialog::MarkdownSaveLossPrompt => "markdown_save_loss_prompt",
        ActiveDialog::OdtSaveLossPrompt => "odt_save_loss_prompt",
        ActiveDialog::PasteSpecial => "paste_special",
        ActiveDialog::PageBorders => "page_borders",
        ActiveDialog::ProtectDocument => "protect_document",
        ActiveDialog::Settings => "settings",
        ActiveDialog::OnboardingWizard => "onboarding_wizard",
        ActiveDialog::EditionAction => "edition_action",
        ActiveDialog::InsertSymbol => "insert_symbol",
        ActiveDialog::GoTo => "go_to",
        ActiveDialog::DocumentProperties => "document_properties",
        ActiveDialog::InsertTable => "insert_table",
        ActiveDialog::DropCap => "drop_cap",
        ActiveDialog::LineNumbers => "line_numbers",
        ActiveDialog::TableFormula => "table_formula",
        ActiveDialog::TableSort => "table_sort",
        ActiveDialog::ConvertTextTable { .. } => "convert_text_table",
        ActiveDialog::MultilevelList => "multilevel_list",
        ActiveDialog::Caption => "caption",
        ActiveDialog::TableOfFigures => "table_of_figures",
        ActiveDialog::CrossReference => "cross_reference",
        ActiveDialog::MarkIndexEntry => "mark_index_entry",
        ActiveDialog::InsertIndex => "insert_index",
        ActiveDialog::ManageSources => "manage_sources",
        ActiveDialog::InsertCitation => "insert_citation",
        ActiveDialog::MasterDocument => "master_document",
        ActiveDialog::MasterApplyTemplate => "master_apply_template",
        ActiveDialog::ConvertToMasterPrompt => "convert_master_prompt",
        ActiveDialog::ConvertToMasterDocument => "convert_master_document",
        ActiveDialog::MultiOpenPrompt => "multi_open_prompt",
        ActiveDialog::MarkTocEntry => "mark_toc_entry",
        ActiveDialog::CompressImage => "compress_image",
        ActiveDialog::InsertShape => "insert_shape",
        ActiveDialog::ShapeProperties => "shape_properties",
        ActiveDialog::ShapeResize => "shape_resize",
        ActiveDialog::SmartArt => "smart_art",
        ActiveDialog::InsertBarcode => "insert_barcode",
        ActiveDialog::InsertMediaOle => "insert_media_ole",
        ActiveDialog::ContentControl => "content_control",
        ActiveDialog::Thesaurus => "thesaurus",
        ActiveDialog::Hyphenation => "hyphenation",
        ActiveDialog::MergeDocuments => "merge_documents",
        ActiveDialog::PrivacyInspector => "privacy_inspector",
        ActiveDialog::Redaction => "redaction",
        ActiveDialog::ExportLossPrompt => "export_loss_prompt",
        ActiveDialog::ColorPicker => "color_picker",
        ActiveDialog::BatchExport => "batch_export",
        ActiveDialog::ImportNotices => "import_notices",
        ActiveDialog::FontViewer => "font_viewer",
        ActiveDialog::MailMerge => "mail_merge",
        ActiveDialog::UpdateCheck => "update_check",
    }
}

/// Returns whether a native dialog window may be resized by the user.
///
/// Dialog windows are fixed-size by default so every panel fits without scrollbars.
/// Add manual exceptions here only for dialogs whose content intentionally scales with window size.
#[must_use]
pub(crate) const fn dialog_is_resizable(dialog: &ActiveDialog) -> bool {
    matches!(dialog, ActiveDialog::Print | ActiveDialog::ImportNotices)
}

const fn dialog_default_height_for_kind(dialog: &ActiveDialog) -> f32 {
    if let Some(tab_h) = tabbed_dialog_panel_height_px(*dialog) {
        return tab_h + tabbed_dialog_chrome_height_px(*dialog);
    }
    match dialog {
        ActiveDialog::Print | ActiveDialog::DocumentProperties => 720.0,
        ActiveDialog::PageSetup | ActiveDialog::Equation | ActiveDialog::ContentControl => 720.0,
        ActiveDialog::MultilevelList => 700.0,
        ActiveDialog::ModifyStyle => style_dialogs::MODIFY_STYLE_DIALOG_HEIGHT_PX,
        ActiveDialog::NewStyle => style_dialogs::NEW_STYLE_DIALOG_HEIGHT_PX,
        ActiveDialog::TableStyle => 700.0,
        ActiveDialog::SmartArt | ActiveDialog::ShapeProperties => 640.0,
        ActiveDialog::ManageSources => 620.0,
        ActiveDialog::ManageStyles | ActiveDialog::Redaction => 620.0,
        ActiveDialog::MergeDocuments => 580.0,
        ActiveDialog::PageBorders => 610.0,
        ActiveDialog::CompressImage => 620.0,
        ActiveDialog::InsertTable | ActiveDialog::OnboardingWizard => 600.0,
        ActiveDialog::LineNumbers => 575.0,
        ActiveDialog::Hyphenation => 550.0,
        ActiveDialog::InsertShape | ActiveDialog::DropCap => 520.0,
        ActiveDialog::ImportNotices | ActiveDialog::Thesaurus | ActiveDialog::BordersAndShading => {
            500.0
        }
        ActiveDialog::InsertCitation => 490.0,
        ActiveDialog::RecoveryPrompt | ActiveDialog::MasterDocument => 460.0,
        ActiveDialog::MasterApplyTemplate => {
            master_template_dialog::MASTER_APPLY_TEMPLATE_HEIGHT_PX
        }
        ActiveDialog::ConvertToMasterPrompt => {
            convert_master_dialog::CONVERT_MASTER_PROMPT_HEIGHT_PX
        }
        ActiveDialog::ConvertToMasterDocument => {
            convert_master_dialog::CONVERT_MASTER_DIALOG_HEIGHT_PX
        }
        ActiveDialog::MultiOpenPrompt => multi_open_dialog::MULTI_OPEN_PROMPT_HEIGHT_PX,
        ActiveDialog::PrivacyInspector => 450.0,
        ActiveDialog::PasteSpecial => 430.0,
        ActiveDialog::Spelling => 420.0,
        ActiveDialog::InsertIndex | ActiveDialog::CrossReference => 400.0,
        ActiveDialog::Bookmark | ActiveDialog::BatchExport => 390.0,
        ActiveDialog::CompareDocuments => 380.0,
        ActiveDialog::Caption | ActiveDialog::TableSort => 370.0,
        ActiveDialog::MarkIndexEntry
        | ActiveDialog::MarkdownSaveLossPrompt
        | ActiveDialog::OdtSaveLossPrompt
        | ActiveDialog::ExportLossPrompt => 360.0,
        ActiveDialog::About => 440.0,
        ActiveDialog::UpdateCheck => 440.0,
        ActiveDialog::TableFormula => 330.0,
        ActiveDialog::MarkTocEntry => 320.0,
        ActiveDialog::Hyperlink => 310.0,
        ActiveDialog::ConvertTextTable { .. } => 300.0,
        ActiveDialog::TableOfFigures => 270.0,
        ActiveDialog::ColorPicker => color_picker::COLOR_PICKER_DIALOG_HEIGHT_PX,
        ActiveDialog::FontViewer => font_viewer::FONT_VIEWER_DIALOG_HEIGHT_PX,
        ActiveDialog::MailMerge => mail_merge_dialog::MAIL_MERGE_DIALOG_HEIGHT_PX,
        ActiveDialog::Compliance => compliance_dialog::COMPLIANCE_DIALOG_HEIGHT_PX,
        ActiveDialog::ComplianceCorrect => compliance_dialog::COMPLIANCE_CORRECT_DIALOG_HEIGHT_PX,
        ActiveDialog::LanguagesOverview => {
            languages_overview_dialog::LANGUAGES_OVERVIEW_DIALOG_HEIGHT_PX
        }
        ActiveDialog::EditionAction => edition_action_dialog::EDITION_ACTION_DIALOG_HEIGHT_PX,
        ActiveDialog::WordCount => find_replace::WORD_COUNT_DIALOG_HEIGHT_PX,
        ActiveDialog::Language => 540.0,
        ActiveDialog::SplitCell
        | ActiveDialog::SaveNamedVersion
        | ActiveDialog::UnsavedChangesPrompt => 220.0,
        _ => 480.0,
    }
}

fn resolve_dialog_window_title(
    ws: &AppWorkspaceView,
    dialog: ActiveDialog,
    cat: &Catalog,
) -> String {
    if dialog == ActiveDialog::SmartArt && ws.dialog_host.smart_art.editing_drawing_id.is_some() {
        cat.translate("dialogs.smartArt.editTitle")
    } else if dialog == ActiveDialog::InsertBarcode
        && ws.dialog_host.barcode.editing_drawing_id.is_some()
    {
        cat.translate("dialogs.barcode.editTitle")
    } else if dialog == ActiveDialog::Equation
        && ws.dialog_host.equation.editing_equation_id.is_none()
    {
        cat.translate("dialogs.equation.insertTitle")
    } else if dialog == ActiveDialog::ContentControl
        && ws.dialog_host.content_control.editing_sdt_id.is_none()
    {
        cat.translate("dialogs.contentControl.insertTitle")
    } else if dialog == ActiveDialog::EditionAction {
        ws.dialog_host
            .edition_action
            .action
            .as_ref()
            .map_or_else(|| "Edition Action".to_owned(), |a| a.label.clone())
    } else if dialog == ActiveDialog::UpdateCheck
        && matches!(
            ws.dialog_host.update.phase,
            update_dialog::UpdateDialogPhase::Available(_)
                | update_dialog::UpdateDialogPhase::Downloading { .. }
                | update_dialog::UpdateDialogPhase::ReadyToInstall { .. }
        )
    {
        cat.translate("update.titleAvailable")
    } else {
        dialog_title_for_kind(&dialog, cat)
    }
}

fn collect_display_work_areas(cx: &App) -> (Vec<gpui_kit::DisplayId>, Vec<DisplayWorkArea>) {
    let raw_displays = cx.displays();
    let mut ids = Vec::with_capacity(raw_displays.len());
    let mut areas = Vec::with_capacity(raw_displays.len());
    for disp in raw_displays {
        ids.push(disp.id());
        let vb = disp.visible_bounds();
        areas.push(DisplayWorkArea {
            uuid: disp.uuid().ok().map(|u| u.to_string()),
            visible_x: f32::from(vb.origin.x),
            visible_y: f32::from(vb.origin.y),
            visible_w: f32::from(vb.size.width),
            visible_h: f32::from(vb.size.height),
        });
    }
    (ids, areas)
}

fn read_window_placement(win: &Window, cx: &App) -> Option<DialogWindowPlacement> {
    let wb = win.bounds();
    let x_px = f32::from(wb.origin.x);
    let y_px = f32::from(wb.origin.y);
    if !x_px.is_finite() || !y_px.is_finite() {
        return None;
    }
    let display_uuid = win
        .display(cx)
        .and_then(|d| d.uuid().ok())
        .map(|u| u.to_string());
    Some(DialogWindowPlacement {
        display_uuid,
        x_px,
        y_px,
    })
}

fn capture_dialog_placement_from_window(
    ws: &mut AppWorkspaceView,
    dialog: &ActiveDialog,
    win: &Window,
    cx: &App,
) {
    if *dialog == ActiveDialog::None {
        return;
    }
    if let Some(placed) = read_window_placement(win, cx) {
        ws.state
            .settings
            .dialog_positions
            .insert(dialog_persistence_key(dialog).to_owned(), placed);
    }
}

pub(crate) fn persist_and_close_dialog_window(
    ws: &mut AppWorkspaceView,
    current_window: &mut Window,
    cx: &mut App,
) {
    ws.dialog_host.cancel_pending_dialog_mount();
    let mounted = ws.dialog_host.mounted_dialog;
    if let Some(handle) = ws.dialog_host.dialog_window_handle.take() {
        if handle == current_window.window_handle() {
            capture_dialog_placement_from_window(ws, &mounted, current_window, cx);
            let _ = ws.state.sync_and_persist_settings();
            current_window.remove_window();
        } else {
            let captured = handle
                .update(cx, |_, win, app| {
                    let placed = read_window_placement(win, app);
                    win.remove_window();
                    placed
                })
                .ok()
                .flatten();
            if mounted != ActiveDialog::None
                && let Some(placed) = captured
            {
                ws.state
                    .settings
                    .dialog_positions
                    .insert(dialog_persistence_key(&mounted).to_owned(), placed);
            }
            let _ = ws.state.sync_and_persist_settings();
        }
    }
    ws.dialog_host.mounted_dialog = ActiveDialog::None;
}

pub(super) fn run_on_workspace_window<F>(
    ws: &AppWorkspaceView,
    cx: &mut Context<AppWorkspaceView>,
    f: F,
) where
    F: FnOnce(&mut AppWorkspaceView, &mut Window, &mut Context<AppWorkspaceView>) + 'static,
{
    let Some(ws_handle) = ws.dialog_host.workspace_window_handle else {
        return;
    };
    let weak = cx.entity().downgrade();
    cx.defer(move |app| {
        let _ = ws_handle.update(app, |_, win, app| {
            let _ = weak.update(app, |view, cx| {
                f(view, win, cx);
            });
        });
    });
}

fn focus_workspace_canvas_deferred(
    ws: &AppWorkspaceView,
    current_window: &mut Window,
    cx: &mut App,
) {
    let canvas_focus = ws.canvas_view.read(cx).focus_handle(cx);
    if let Some(ws_handle) = ws.dialog_host.workspace_window_handle {
        if ws_handle == current_window.window_handle() {
            current_window.focus(&canvas_focus, cx);
        } else {
            cx.defer(move |app| {
                let _ = ws_handle.update(app, |_, win, app| {
                    win.activate_window();
                    win.focus(&canvas_focus, app);
                });
            });
        }
    } else {
        current_window.focus(&canvas_focus, cx);
    }
}

struct DialogWindowView {
    workspace: Entity<AppWorkspaceView>,
    dialog: ActiveDialog,
    focus_handle: FocusHandle,
    show_mnemonics: bool,
    last_recorded_origin: Option<(f32, f32)>,
    _workspace_obs: Subscription,
}

fn is_bare_f1_keystroke(ks: &gpui_kit::Keystroke) -> bool {
    ks.key.eq_ignore_ascii_case("f1")
        && !ks.modifiers.shift
        && !ks.modifiers.control
        && !ks.modifiers.alt
        && !ks.modifiers.platform
}

const fn should_bypass_dialog_shortcuts(dialog: ActiveDialog, capturing_shortcut: bool) -> bool {
    matches!(
        dialog,
        ActiveDialog::Settings | ActiveDialog::NewStyle | ActiveDialog::ModifyStyle
    ) && capturing_shortcut
}

impl DialogWindowView {
    fn new(
        workspace: Entity<AppWorkspaceView>,
        dialog: ActiveDialog,
        cx: &mut Context<Self>,
    ) -> Self {
        let _workspace_obs = cx.observe(&workspace, |_, _, cx| cx.notify());
        Self {
            workspace,
            dialog,
            focus_handle: cx.focus_handle(),
            show_mnemonics: false,
            last_recorded_origin: None,
            _workspace_obs,
        }
    }

    fn shortcuts_bypassed(&self, cx: &App) -> bool {
        let host = &self.workspace.read(cx).dialog_host;
        let capturing = host.settings.capturing_shortcut
            || (host.new_style.active_sub_editor
                == Some(style_format_editors::StyleSubEditor::ShortcutKey)
                && host.new_style.format.shortcut.capturing)
            || (host.modify_style.active_sub_editor
                == Some(style_format_editors::StyleSubEditor::ShortcutKey)
                && host.modify_style.format.shortcut.capturing);
        should_bypass_dialog_shortcuts(self.dialog, capturing)
    }

    fn handle_escape_in_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let dialog = self.dialog;
        self.workspace.update(cx, |ws, ws_cx| {
            if dialog == ActiveDialog::NewStyle
                && style_format_editors::cancel_style_sub_editor(
                    ws,
                    style_format_editors::StyleEditorHostKind::New,
                    window,
                    ws_cx,
                )
            {
                return;
            }
            if dialog == ActiveDialog::ModifyStyle
                && style_format_editors::cancel_style_sub_editor(
                    ws,
                    style_format_editors::StyleEditorHostKind::Modify,
                    window,
                    ws_cx,
                )
            {
                return;
            }
            if dialog == ActiveDialog::ColorPicker {
                color_picker::cancel_color_picker_dialog(ws, window, ws_cx);
            } else if dialog == ActiveDialog::ConvertToMasterDocument
                && ws.dialog_host.convert_master.is_converting
            {
                // Ignore Escape while background conversion is actively writing files.
            } else {
                cancel_pending_prompt_state_for_dialog(ws, dialog, ws_cx);
                close_active_modal(ws, window, ws_cx);
            }
        });
    }

    fn handle_modifiers_changed(
        &mut self,
        ev: &gpui_kit::ModifiersChangedEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = mnemonics::next_alt_mnemonic_reveal(&ev.modifiers, self.shortcuts_bypassed(cx));
        if self.show_mnemonics != next {
            self.show_mnemonics = next;
            cx.notify();
        }
    }

    fn handle_capture_key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let bypassed = self.shortcuts_bypassed(cx);
        if bypassed {
            if self.show_mnemonics {
                self.show_mnemonics = false;
                cx.notify();
            }
            return;
        }
        if is_bare_f1_keystroke(&ev.keystroke) {
            let locale = self.workspace.read(cx).state.session.locale();
            if let Some(url) = crate::ui::help::dialog_help_url(self.dialog, locale) {
                cx.open_url(&url);
                cx.stop_propagation();
                window.prevent_default();
            }
            return;
        }
        let dialog = self.dialog;
        if let Some(reverse) = mnemonics::is_dialog_ctrl_tab(&ev.keystroke, bypassed) {
            let handled = self.workspace.update(cx, |ws, ws_cx| {
                mnemonics::handle_dialog_ctrl_tab(ws, dialog, reverse, ws_cx)
            });
            if handled {
                cx.stop_propagation();
                window.prevent_default();
            }
            return;
        }
        let replace_mode = self
            .workspace
            .read(cx)
            .dialog_host
            .find_replace
            .replace_mode;
        if let Some(action) = mnemonics::resolve_mnemonic_action(
            dialog,
            replace_mode,
            &ev.keystroke,
            bypassed,
            mnemonics::current_key_platform(),
        ) {
            self.show_mnemonics = false;
            self.workspace.update(cx, |ws, ws_cx| {
                mnemonics::dispatch_dialog_mnemonic(ws, dialog, action, window, ws_cx);
            });
            cx.stop_propagation();
            window.prevent_default();
        }
    }

    fn handle_input_escape_action(
        &mut self,
        _: &InputEscape,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shortcuts_bypassed(cx) {
            return;
        }
        self.handle_escape_in_dialog(window, cx);
        cx.stop_propagation();
        window.prevent_default();
    }

    fn handle_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.shortcuts_bypassed(cx) {
            return;
        }
        if crate::keymap_bridge::is_escape_key(&ev.keystroke.key)
            && !ev.keystroke.modifiers.control
            && !ev.keystroke.modifiers.alt
            && !ev.keystroke.modifiers.platform
        {
            self.handle_escape_in_dialog(window, cx);
            cx.stop_propagation();
            window.prevent_default();
            return;
        }
        let key = ev.keystroke.key.as_str();
        if (key.eq_ignore_ascii_case("enter") || key.eq_ignore_ascii_case("return"))
            && !ev.keystroke.modifiers.shift
            && !ev.keystroke.modifiers.control
            && !ev.keystroke.modifiers.alt
        {
            let dialog = self.dialog;
            self.workspace.update(cx, |ws, ws_cx| {
                confirm_and_close_dialog(ws, dialog, window, ws_cx);
            });
        }
    }
}

impl gpui_kit::Focusable for DialogWindowView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DialogWindowView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let wb = window.bounds();
        let cur_origin = (f32::from(wb.origin.x), f32::from(wb.origin.y));
        if self.last_recorded_origin != Some(cur_origin) {
            self.last_recorded_origin = Some(cur_origin);
            let dialog = self.dialog;
            self.workspace.update(cx, |ws, ws_cx| {
                capture_dialog_placement_from_window(ws, &dialog, window, ws_cx);
            });
        }

        let has_drops = !self
            .workspace
            .read(cx)
            .dialog_host
            .pending_gpu_drops
            .is_empty();
        if has_drops {
            self.workspace.update(cx, |ws, _| {
                ws.drain_dialog_gpu_drops(window);
            });
        }

        let show_mnemonics = self.show_mnemonics && !self.shortcuts_bypassed(cx);
        let weak_ws = self.workspace.downgrade();
        let ws = self.workspace.read(cx);
        let locale = ws.state.session.locale();
        let cat = catalog(locale);
        let (body_items, footer) = mnemonics::with_dialog_mnemonics_scope(show_mnemonics, || {
            build_dialog_content_and_footer(ws, self.dialog, weak_ws, cat, cx)
        });
        let help_url = crate::ui::help::dialog_help_url(self.dialog, locale);
        let help_btn = help_url.map(|url| {
            mnemonics::button_with_mnemonic(
                "dlg-help",
                Some('H'),
                &cat.translate("help.dialogButton"),
                show_mnemonics,
                cx,
            )
            .outline()
            .icon(lucide_15_icon(IconName::CircleQuestionMark))
            .tooltip(cat.translate("help.dialogTooltip"))
            .on_click(move |_, _, app| app.open_url(&url))
        });

        let body_container = v_flex()
            .flex_1()
            .min_h(px(0.0))
            .overflow_hidden()
            .w_full()
            .min_w_0()
            .px_5()
            .pt_4()
            .pb_2()
            .gap_3()
            .children(body_items)
            .into_any_element();

        let footer_row = h_flex()
            .flex_row_dir(cx)
            .items_center()
            .justify_between()
            .gap_3()
            .pt_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .w_full()
            .children(help_btn)
            .child(div().flex_1().min_w_0().child(footer));

        if window.focused(cx).is_none() {
            window.focus(&self.focus_handle, cx);
        }

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .track_focus(&self.focus_handle)
            .on_modifiers_changed(cx.listener(Self::handle_modifiers_changed))
            .capture_key_down(cx.listener(Self::handle_capture_key_down))
            .on_key_down(cx.listener(Self::handle_key_down))
            .on_action(cx.listener(Self::handle_input_escape_action))
            .child(body_container)
            .child(
                div()
                    .flex_none()
                    .w_full()
                    .px_5()
                    .pb_4()
                    .pt_1()
                    .child(footer_row),
            )
    }
}

fn open_deferred_dialog_window(
    weak: WeakEntity<AppWorkspaceView>,
    dialog: ActiveDialog,
    mount_gen: u64,
    options: WindowOptions,
    app: &mut App,
) {
    let Some(workspace_entity) = weak.upgrade() else {
        return;
    };
    let is_current = {
        let ws = workspace_entity.read(app);
        ws.dialog_host.is_pending_mount_current(dialog, mount_gen)
            && ws.state.chrome.active_dialog == dialog
    };
    if !is_current {
        return;
    }

    let ws_for_window = workspace_entity.clone();
    let weak_for_window = weak.clone();
    let opened = gpui_kit::open_window(options, app, move |dialog_window, cx| {
        let mut first_key = None;
        ws_for_window.update(cx, |ws, ws_cx| {
            ws.dialog_host.inputs.clear();
            ws.dialog_host._subs.clear();
            first_key = prepare_dialog_state_and_inputs(ws, dialog, dialog_window, ws_cx);
            ws.dialog_host.mounted_dialog = dialog;
            if dialog == ActiveDialog::Print {
                ws.schedule_print_preview_render(dialog_window, ws_cx);
            } else if dialog == ActiveDialog::ConvertToMasterDocument {
                ws.schedule_convert_master_thumbnails(ws_cx);
            }
        });

        let w_close = weak_for_window.clone();
        dialog_window.on_window_should_close(cx, move |win, app| {
            let _ = w_close.update(app, |ws, ws_cx| {
                capture_dialog_placement_from_window(ws, &dialog, win, ws_cx);
                let _ = ws.state.sync_and_persist_settings();
                if ws.dialog_host.dialog_window_handle == Some(win.window_handle()) {
                    ws.dialog_host.dialog_window_handle = None;
                }
                if ws.dialog_host.mounted_dialog == dialog {
                    cleanup_closed_dialog(ws, dialog, win, ws_cx);
                }
            });
            true
        });

        let dialog_view = cx.new(|cx| DialogWindowView::new(ws_for_window, dialog, cx));
        let dialog_focus = dialog_view.read(cx).focus_handle(cx);

        let w_focus = weak_for_window.clone();
        dialog_window.defer(cx, move |win, app| {
            let focused_input = w_focus
                .update(app, |ws, ws_cx| {
                    if let Some(k) = first_key
                        && let Some(ent) = ws.dialog_host.inputs.get(k).cloned()
                    {
                        ent.update(ws_cx, |inp, cx| inp.focus(win, cx));
                        return true;
                    }
                    false
                })
                .unwrap_or(false);
            if !focused_input {
                win.focus(&dialog_focus, app);
            }
        });

        dialog_view
    });

    match opened {
        Ok((handle, _)) => {
            let kept = workspace_entity.update(app, |ws, ws_cx| {
                let kept = ws
                    .dialog_host
                    .finish_dialog_mount(dialog, mount_gen, handle);
                ws_cx.notify();
                kept
            });
            if !kept {
                let _ = handle.update(app, |_, win, _| win.remove_window());
            }
        }
        Err(err) => {
            workspace_entity.update(app, |ws, ws_cx| {
                if ws.dialog_host.fail_dialog_mount(dialog, mount_gen) {
                    ws.state.chrome.active_dialog = ActiveDialog::None;
                    ws.state.chrome.last_status_banner = Some(err.to_string());
                }
                ws_cx.notify();
            });
        }
    }
}

impl AppWorkspaceView {
    /// Mounts (or replaces) the active modal dialog in a draggable native window with persisted
    /// multi-monitor coordinates.
    pub(crate) fn mount_active_dialog(
        &mut self,
        dialog: ActiveDialog,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if dialog == ActiveDialog::None {
            persist_and_close_dialog_window(self, window, cx);
            return;
        }
        if self.dialog_host.dialog_window_handle.is_some() {
            persist_and_close_dialog_window(self, window, cx);
        }

        let cat = catalog(self.state.session.locale());
        let title = resolve_dialog_window_title(self, dialog, cat);
        let width_px = dialog_width_for_kind(&dialog);
        let height_px = if dialog == ActiveDialog::WordCount {
            self.dialog_host.word_count.refresh(&mut self.state.session);
            find_replace::word_count_dialog_height_px(
                self.dialog_host.word_count.stats.has_selection,
            )
        } else {
            dialog_default_height_for_kind(&dialog)
        };

        let (display_ids, display_areas) = collect_display_work_areas(cx);
        let parent_bounds = self
            .dialog_host
            .workspace_window_bounds
            .unwrap_or_else(|| window.bounds());
        let parent_rect = RectF {
            x: f32::from(parent_bounds.origin.x),
            y: f32::from(parent_bounds.origin.y),
            width: f32::from(parent_bounds.size.width),
            height: f32::from(parent_bounds.size.height),
        };
        let key = dialog_persistence_key(&dialog);
        let saved = self.state.settings.dialog_positions.get(key);
        let (target_rect, matched_idx) = resolve_dialog_window_bounds(
            saved,
            &display_areas,
            Some(parent_rect),
            (width_px, height_px),
        );
        let display_id = matched_idx.and_then(|i| display_ids.get(i).copied());
        let bounds = Bounds::new(
            point(px(target_rect.x), px(target_rect.y)),
            size(px(target_rect.width), px(target_rect.height)),
        );
        let resizable = dialog_is_resizable(&dialog);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            display_id,
            titlebar: Some(TitlebarOptions {
                title: Some(title.into()),
                ..Default::default()
            }),
            is_movable: true,
            is_resizable: resizable,
            is_minimizable: false,
            window_min_size: resizable.then_some(size(px(width_px), px(height_px))),
            ..Default::default()
        };

        let mount_gen = self.dialog_host.begin_dialog_mount(dialog);
        let weak = cx.entity().downgrade();
        // Open the native dialog window outside any active `AppWorkspaceView` entity lease;
        // `gpui_kit::open_window` runs its builder synchronously and updates `AppWorkspaceView`.
        cx.defer(move |app| {
            open_deferred_dialog_window(weak, dialog, mount_gen, options, app);
        });
    }

    pub(crate) fn drain_dialog_gpu_drops(&mut self, window: &mut Window) {
        for img in self.dialog_host.take_pending_gpu_drops() {
            let _ = window.drop_image(img);
        }
    }

    pub(crate) fn sync_active_dialog_to_window(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.drain_dialog_gpu_drops(window);
        let target = self.state.chrome.active_dialog;
        let mounted = self.dialog_host.mounted_dialog;
        if target == ActiveDialog::None {
            let had_open_window =
                mounted != ActiveDialog::None || self.dialog_host.dialog_window_handle.is_some();
            if had_open_window || self.dialog_host.pending_dialog_mount.is_some() {
                self.dialog_host.release_print_preview();
                self.dialog_host.release_smartart_preview();
                self.dialog_host.release_equation_preview();
                self.dialog_host.release_barcode_preview();
                self.dialog_host.release_convert_master_previews();
                persist_and_close_dialog_window(self, window, cx);
                if had_open_window {
                    focus_workspace_canvas_deferred(self, window, cx);
                }
            }
        } else if self.dialog_host.should_mount_dialog(target) {
            self.mount_active_dialog(target, window, cx);
        }
    }

    pub(crate) fn open_color_picker_dialog(
        &mut self,
        target: color_picker::ColorPickerTarget,
        initial_color: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dialog_host.color_picker = color_picker::ColorPickerDialogState::from_optional_color(
            target,
            initial_color.as_deref(),
        );
        self.state.chrome.active_dialog = ActiveDialog::ColorPicker;
        self.sync_active_dialog_to_window(window, cx);
        cx.notify();
    }

    pub(crate) fn refresh_smartart_dialog_preview(&mut self) {
        let dark = self.state.session.dark_canvas();
        let pkg = self.state.session.package();
        let fonts = self.state.session.fonts();
        self.dialog_host.smart_art.refresh_preview_image(
            pkg,
            fonts,
            dark,
            320,
            210,
            &mut self.dialog_host.pending_gpu_drops,
        );
    }

    pub(crate) fn refresh_barcode_dialog_preview(&mut self) {
        let dark = self.state.session.dark_canvas();
        let fonts = self.state.session.fonts();
        let cat = catalog(self.state.session.locale());
        self.dialog_host.barcode.refresh_preview_image(
            fonts,
            dark,
            220,
            200,
            cat,
            &mut self.dialog_host.pending_gpu_drops,
        );
    }

    pub(crate) fn refresh_equation_dialog_preview(&mut self) {
        let dark = self.state.session.dark_canvas();
        let pkg = self.state.session.package();
        let fonts = self.state.session.fonts();
        self.dialog_host.equation.refresh_preview_image(
            pkg,
            fonts,
            dark,
            680,
            108,
            &mut self.dialog_host.pending_gpu_drops,
        );
    }

    pub(crate) fn refresh_print_dialog_preview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let _ = window;
        self.refresh_print_dialog_preview_cx(cx);
    }

    pub(crate) fn refresh_print_dialog_preview_cx(&mut self, cx: &mut Context<Self>) {
        let cat = catalog(self.state.session.locale());
        self.dialog_host.print.rebuild_plan_and_imposed(cat);
        if self.dialog_host.print.imposed_pages.is_empty() {
            self.dialog_host.release_print_preview();
            cx.notify();
            return;
        }
        self.schedule_print_preview_render_cx(cx);
    }

    pub(crate) fn schedule_print_preview_render(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.schedule_print_preview_render_cx(cx);
    }

    pub(crate) fn schedule_print_preview_render_cx(&mut self, cx: &mut Context<Self>) {
        self.dialog_host.print.preview_generation += 1;
        let preview_gen = self.dialog_host.print.preview_generation;
        let sheet = self
            .dialog_host
            .print
            .imposed_pages
            .get(self.dialog_host.print.preview_sheet_index)
            .cloned();
        let fonts = Arc::clone(self.state.session.fonts_arc());
        self.dialog_host.print.is_rendering_preview = sheet.is_some();
        cx.notify();

        let Some(sheet_page) = sheet else {
            self.dialog_host.release_print_preview();
            return;
        };
        cx.spawn(async move |weak, cx| {
            let rendered = cx
                .background_executor()
                .spawn(
                    async move { print_dialog::rasterize_print_preview_sheet(&sheet_page, &fonts) },
                )
                .await;
            let _ = weak.update(cx, |view, cx| {
                let active = view.state.chrome.active_dialog;
                if view
                    .dialog_host
                    .apply_print_preview_result(active, preview_gen, rendered)
                {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn trigger_async_printer_discovery(&mut self, cx: &mut Context<Self>) {
        self.dialog_host.print.printer_discovery_generation = self
            .dialog_host
            .print
            .printer_discovery_generation
            .wrapping_add(1);
        let discovery_gen = self.dialog_host.print.printer_discovery_generation;
        self.dialog_host.print.is_discovering_printers = true;

        cx.spawn(async move |weak, cx| {
            let discovered = cx
                .background_executor()
                .spawn(async move {
                    use rocx_print::PrinterDiscoveryProvider as _;
                    rocx_print::OsPrinterDiscovery.discover_printers()
                })
                .await;
            let _ = weak.update(cx, |view, cx| {
                if view.state.chrome.active_dialog != ActiveDialog::Print {
                    return;
                }
                let prev_color = view.dialog_host.print.color_mode;
                if view
                    .dialog_host
                    .print
                    .apply_discovered_printers(discovery_gen, discovered)
                {
                    if view.dialog_host.print.color_mode != prev_color {
                        view.refresh_print_dialog_preview_cx(cx);
                    } else {
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn trigger_async_print_submit(&mut self, cx: &mut Context<Self>) {
        let cat = catalog(self.state.session.locale());
        if let Err(err) =
            print_dialog::PrintDialogState::check_print_sandbox(self.state.session.sandbox())
        {
            self.dialog_host.print.validation_error = Some(err);
            cx.notify();
            return;
        }
        let cfg = match self.dialog_host.print.build_pipeline_config(cat) {
            Ok(c) => c,
            Err(err) => {
                self.dialog_host.print.validation_error = Some(err);
                cx.notify();
                return;
            }
        };
        let pages = self.dialog_host.print.source_pages.clone();
        if pages.is_empty() {
            return;
        }
        let comments = self.dialog_host.print.printable_comments.clone();
        let fonts = Arc::clone(self.state.session.fonts_arc());
        let job_title = print_dialog::title_stem_from_path(
            self.state.session.lifecycle().source_path.as_deref(),
            cat,
        );
        self.dialog_host.print.is_printing = true;
        self.dialog_host.print.validation_error = None;
        self.dialog_host.print.status_message = Some(cat.translate("toolbar.printPreparing"));
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    print_dialog::execute_print_submission_with_comments_sync(
                        &pages, &comments, &fonts, &cfg, &job_title,
                    )
                })
                .await;
            let _ = weak.update(cx, |view, cx| {
                let c = catalog(view.state.session.locale());
                view.dialog_host.print.is_printing = false;
                match result {
                    Ok(path_str) => {
                        view.dialog_host.print.status_message =
                            Some(fmt_key(c, "print.submitted", &[("path", &path_str)]));
                    }
                    Err(err) => {
                        view.dialog_host.print.validation_error = Some(fmt_key(
                            c,
                            "toolbar.printFailedMessage",
                            &[("message", &err)],
                        ));
                        view.dialog_host.print.status_message = None;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

fn ensure_dialog_input(
    ws: &mut AppWorkspaceView,
    key: &'static str,
    placeholder: &str,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Entity<InputState> {
    if let Some(existing) = ws.dialog_host.inputs.get(key) {
        return existing.clone();
    }
    let ph = placeholder.to_owned();
    let entity = cx.new(|cx| InputState::new(window, cx).placeholder(ph));
    let sub = cx.subscribe_in(
        &entity,
        window,
        move |view, ent, ev: &InputEvent, win, cx| match ev {
            InputEvent::Change => {
                let val = ent.read(cx).value().to_string();
                sync_input_to_dialog_state(view, key, val, win, cx);
            }
            InputEvent::Blur => {
                normalize_dialog_input_on_blur(view, key, win, cx);
            }
            _ => {}
        },
    );
    ws.dialog_host._subs.push(sub);
    ws.dialog_host.inputs.insert(key, entity.clone());
    entity
}

pub(super) fn sync_input_pair(
    ws: &mut AppWorkspaceView,
    key: &'static str,
    value: &str,
    placeholder: &str,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let _ = ensure_dialog_input(ws, key, placeholder, window, cx);
    ws.dialog_host.set_input_text(key, value, window, cx);
}

fn prepare_dialog_state_and_inputs(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    match dialog {
        ActiveDialog::Font
        | ActiveDialog::Paragraph
        | ActiveDialog::Tabs
        | ActiveDialog::BordersAndShading
        | ActiveDialog::PageBorders
        | ActiveDialog::PageSetup
        | ActiveDialog::TableProperties
        | ActiveDialog::InsertTable
        | ActiveDialog::SplitCell
        | ActiveDialog::TableFormula
        | ActiveDialog::TableSort
        | ActiveDialog::ConvertTextTable { .. }
        | ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize
        | ActiveDialog::CompressImage
        | ActiveDialog::InsertShape
        | ActiveDialog::ShapeProperties
        | ActiveDialog::SmartArt
        | ActiveDialog::InsertBarcode
        | ActiveDialog::InsertMediaOle
        | ActiveDialog::ContentControl
        | ActiveDialog::Hyperlink
        | ActiveDialog::Bookmark
        | ActiveDialog::Equation
        | ActiveDialog::DropCap
        | ActiveDialog::LineNumbers
        | ActiveDialog::MultilevelList
        | ActiveDialog::Caption
        | ActiveDialog::TableOfFigures
        | ActiveDialog::CrossReference
        | ActiveDialog::MarkIndexEntry
        | ActiveDialog::MarkTocEntry
        | ActiveDialog::InsertIndex
        | ActiveDialog::ManageSources
        | ActiveDialog::InsertCitation
        | ActiveDialog::MasterDocument
        | ActiveDialog::Watermark => prepare_formatting_and_insert_dialog(ws, dialog, window, cx),
        ActiveDialog::FindReplace { replace } => {
            prepare_find_replace_dialog(ws, replace, window, cx)
        }
        ActiveDialog::WordCount => {
            ws.dialog_host.word_count.refresh(&mut ws.state.session);
            None
        }
        ActiveDialog::ProtectDocument => {
            ws.dialog_host.protect_document =
                protect_dialog::ProtectDocumentDialogState::from_session(&ws.state.session);
            None
        }
        ActiveDialog::Settings => {
            let mut st = shell_dialogs::SettingsDialogState::from_state(&ws.state);
            if let Some(tab) = ws.dialog_host.pending_settings_tab.take() {
                st.tab = tab;
            }
            let cat = catalog(ws.state.session.locale());
            if ws.dialog_host.keyboard_recorder_focus.is_none() {
                ws.dialog_host.keyboard_recorder_focus = Some(cx.focus_handle());
            }
            sync_input_pair(
                ws,
                "settings.ui_scale",
                &st.ui_scale_pct_text,
                "100%",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.grid_spacing",
                &st.grid_spacing_pt_text,
                "12 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.baseline_step",
                &st.baseline_step_pt_text,
                "12 pt",
                window,
                cx,
            );
            sync_input_pair(ws, "settings.author", &st.reviewer_author, "", window, cx);
            sync_input_pair(
                ws,
                "settings.dict_word",
                &st.new_dict_word,
                &cat.translate("dialogs.settings.customDictPlaceholder"),
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.keyboard_search",
                &st.keyboard_search_query,
                &cat.translate("dialogs.settings.keyboardSearchPlaceholder"),
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.lt_endpoint",
                &st.languagetool_endpoint,
                "http://127.0.0.1:8081/v2/check",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "settings.lt_timeout",
                &st.languagetool_timeout_ms_text,
                "3000",
                window,
                cx,
            );
            ws.dialog_host.settings = st;
            None
        }
        ActiveDialog::InsertSymbol => {
            let mut st = shell_dialogs::InsertSymbolDialogState::from_settings(&ws.state.settings);
            if !ws
                .state
                .chrome
                .feature_visibility
                .is_symbol_category_visible(st.category)
            {
                st.category = shell_dialogs::SymbolCategory::Common;
            }
            let cat = catalog(ws.state.session.locale());
            if ws.dialog_host.symbol_grid_focus.is_none() {
                ws.dialog_host.symbol_grid_focus = Some(cx.focus_handle());
            }
            sync_input_pair(
                ws,
                "sym.search",
                &st.search_query,
                &cat.translate("dialogs.insertSymbol.searchPlaceholder"),
                window,
                cx,
            );
            ws.dialog_host.insert_symbol = st;
            Some("sym.search")
        }
        ActiveDialog::GoTo => {
            let mut st = shell_dialogs::GoToDialogState::prepare_from_session(
                &ws.state.session,
                &ws.dialog_host.go_to_last_values,
                ws.dialog_host.go_to_last_target,
            );
            if !ws
                .state
                .chrome
                .feature_visibility
                .is_goto_target_visible(st.target_kind)
            {
                st.switch_target(
                    shell_dialogs::GoToTargetKind::Page,
                    &mut ws.dialog_host.go_to_last_values,
                    &mut ws.dialog_host.go_to_last_target,
                );
            }
            let layout_opt = ws.state.session.cached_layout().cloned();
            let nav = crate::ui::object_navigator::collect_object_navigator(
                &mut ws.state.session,
                layout_opt.as_deref(),
            );
            st.populate_from_navigator(&nav);
            sync_input_pair(ws, "goto.value", &st.input_text, "1", window, cx);
            let focus_key = (!st.target_kind.uses_object_list()).then_some("goto.value");
            ws.dialog_host.go_to = st;
            focus_key
        }
        ActiveDialog::DocumentProperties => {
            let cat = rocx_i18n::catalog(ws.state.session.locale());
            let st =
                shell_dialogs::DocumentPropertiesDialogState::from_session(&mut ws.state.session);
            sync_input_pair(ws, "docprops.title", &st.title, "", window, cx);
            sync_input_pair(ws, "docprops.subject", &st.subject, "", window, cx);
            sync_input_pair(ws, "docprops.author", &st.author, "", window, cx);
            sync_input_pair(ws, "docprops.category", &st.category, "", window, cx);
            sync_input_pair(ws, "docprops.keywords", &st.keywords, "", window, cx);
            sync_input_pair(ws, "docprops.description", &st.description, "", window, cx);
            sync_input_pair(
                ws,
                "docprops.first_page_number",
                &st.first_page_number_text,
                "",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "docprops.custom_name",
                &st.custom_new_name,
                &cat.translate("dialogs.docProps.customName"),
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "docprops.custom_value",
                &st.custom_new_value,
                &cat.translate("dialogs.docProps.customValue"),
                window,
                cx,
            );
            ws.dialog_host.document_properties = st;
            Some("docprops.title")
        }
        ActiveDialog::BatchExport => {
            let st = shell_dialogs::BatchExportDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "batch_export.dir", &st.output_dir, "", window, cx);
            ws.dialog_host.batch_export = st;
            Some("batch_export.dir")
        }
        ActiveDialog::NewStyle
        | ActiveDialog::ModifyStyle
        | ActiveDialog::ManageStyles
        | ActiveDialog::TableStyle => prepare_style_dialog(ws, dialog, window, cx),
        ActiveDialog::Spelling
        | ActiveDialog::Compliance
        | ActiveDialog::ComplianceCorrect
        | ActiveDialog::LanguagesOverview
        | ActiveDialog::Thesaurus
        | ActiveDialog::Hyphenation
        | ActiveDialog::Language => prepare_proofing_dialog(ws, dialog, window, cx),
        ActiveDialog::Print => {
            let cat = catalog(ws.state.session.locale());
            let next = print_dialog::PrintDialogState::from_session_with_system(
                &mut ws.state.session,
                ws.state.measurement_system,
                cat,
            );
            ws.dialog_host.replace_print_state(next);
            ws.trigger_async_printer_discovery(cx);
            let rng = ws.dialog_host.print.page_range_text.clone();
            let cop = ws.dialog_host.print.copies_text.clone();
            let hint = cat.translate("print.pageRangeHint");
            sync_input_pair(ws, "print.range", &rng, &hint, window, cx);
            sync_input_pair(ws, "print.copies", &cop, "1", window, cx);
            Some("print.copies")
        }
        ActiveDialog::CompareDocuments => {
            let st = compare_dialog::CompareDialogState::from_session(&ws.state.session);
            let focus_orig = st.original_path.trim().is_empty();
            sync_input_pair(ws, "compare.orig", &st.original_path, "", window, cx);
            sync_input_pair(ws, "compare.rev", &st.revised_path, "", window, cx);
            sync_input_pair(ws, "compare.author", &st.author, "", window, cx);
            ws.dialog_host.compare = st;
            ws.dialog_host.compare_browse_target = None;
            Some(if focus_orig {
                "compare.orig"
            } else {
                "compare.rev"
            })
        }
        ActiveDialog::MergeDocuments => {
            let st = compare_dialog::MergeDialogState::from_session(&ws.state.session);
            let focus_base = st.base_path.trim().is_empty();
            sync_input_pair(ws, "merge.base", &st.base_path, "", window, cx);
            sync_input_pair(ws, "merge.ours", &st.ours_path, "", window, cx);
            sync_input_pair(ws, "merge.theirs", &st.theirs_path, "", window, cx);
            sync_input_pair(ws, "merge.ours_author", &st.ours_author, "", window, cx);
            sync_input_pair(ws, "merge.theirs_author", &st.theirs_author, "", window, cx);
            ws.dialog_host.merge = st;
            ws.dialog_host.merge_browse_target = None;
            Some(if focus_base {
                "merge.base"
            } else {
                "merge.ours"
            })
        }
        ActiveDialog::PrivacyInspector => {
            ws.dialog_host.privacy =
                privacy_dialogs::PrivacyInspectorDialogState::from_session(&ws.state.session);
            None
        }
        ActiveDialog::Redaction => {
            ws.state.chrome.show_redaction_preview = true;
            ws.dialog_host.redaction = privacy_dialogs::RedactionDialogState::from_session(
                &ws.state.session,
                ws.state.chrome.show_redaction_preview,
            );
            sync_input_pair(ws, "redact.search", "", "", window, cx);
            sync_input_pair(
                ws,
                "redact.rect_page",
                &ws.dialog_host.redaction.rect_page.clone(),
                "1",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "redact.rect_x",
                &ws.dialog_host.redaction.rect_x_pt.clone(),
                "72",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "redact.rect_y",
                &ws.dialog_host.redaction.rect_y_pt.clone(),
                "72",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "redact.rect_w",
                &ws.dialog_host.redaction.rect_width_pt.clone(),
                "144",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "redact.rect_h",
                &ws.dialog_host.redaction.rect_height_pt.clone(),
                "24",
                window,
                cx,
            );
            Some("redact.search")
        }
        ActiveDialog::SaveNamedVersion => {
            let cat = catalog(ws.state.session.locale());
            ws.dialog_host.save_named_version =
                compare_dialog::SaveNamedVersionDialogState::default();
            let hint = cat.translate("versionHistory.labelPlaceholder");
            sync_input_pair(ws, "version.save_label", "", &hint, window, cx);
            Some("version.save_label")
        }
        ActiveDialog::PasteSpecial => {
            prepare_paste_special_state_on_open(&mut ws.dialog_host, &ws.state.settings);
            None
        }
        ActiveDialog::ImportNotices => {
            ws.dialog_host.import_notices =
                shell_dialogs::ImportNoticesDialogState::from_session(&ws.state.session);
            None
        }
        ActiveDialog::FontViewer => {
            let cat = catalog(ws.state.session.locale());
            let sys_fonts = ws.system_fonts_slice(cx);
            ws.dialog_host.font_viewer.prepare_on_open(&sys_fonts, cat);
            let sample = ws.dialog_host.font_viewer.sample_text.clone();
            let ph = cat.translate("fontViewer.defaultSample");
            sync_input_pair(ws, "font_viewer.sample", &sample, &ph, window, cx);
            Some("font_viewer.sample")
        }
        ActiveDialog::MailMerge => {
            let cat = catalog(ws.state.session.locale());
            ws.dialog_host
                .mail_merge
                .sync_from_session(&mut ws.state.session);
            ws.dialog_host.mail_merge.error_message = None;
            ws.dialog_host.mail_merge.status_message = None;
            let out_path = ws.dialog_host.mail_merge.output_path.clone();
            let ph = cat.translate("dialogs.mailMerge.outputPath");
            sync_input_pair(ws, "mail_merge.output_path", &out_path, &ph, window, cx);
            Some("mail_merge.output_path")
        }
        ActiveDialog::About => {
            ws.dialog_host.about = proofing_templates::AboutDialogState {
                edition_lines: ws.state.edition_hooks.about_info_lines(&ws.state.profile),
                license_prompt: ws
                    .state
                    .edition_hooks
                    .about_license_prompt(&ws.state.profile),
                ..proofing_templates::AboutDialogState::default()
            };
            sync_input_pair(
                ws,
                "about.license_paste",
                "",
                "Paste license file contents...",
                window,
                cx,
            );
            None
        }
        ActiveDialog::OnboardingWizard => {
            let preserve = ws.dialog_host.pending_preserve_dialog.take()
                == Some(ActiveDialog::OnboardingWizard);
            if !preserve {
                ws.dialog_host.onboarding =
                    onboarding_dialog::OnboardingWizardDialogState::from_visibility(
                        ws.state.chrome.feature_visibility,
                        ws.state.session.locale(),
                        !ws.state.chrome.feature_visibility.onboarding_completed,
                    );
            }
            None
        }
        ActiveDialog::None
        | ActiveDialog::UpdateCheck
        | ActiveDialog::RecoveryPrompt
        | ActiveDialog::UnsavedChangesPrompt
        | ActiveDialog::MarkdownSaveLossPrompt
        | ActiveDialog::OdtSaveLossPrompt
        | ActiveDialog::ExportLossPrompt
        | ActiveDialog::ConvertToMasterPrompt
        | ActiveDialog::MultiOpenPrompt => None,
        ActiveDialog::MasterApplyTemplate => {
            let return_to_master =
                std::mem::take(&mut ws.dialog_host.pending_return_to_master_dialog);
            let mut st =
                master_template_dialog::MasterApplyTemplateDialogState::from_session_and_profile(
                    &ws.state.session,
                    &ws.state.profile,
                );
            st.return_to_master_dialog = return_to_master;
            let cat = catalog(ws.state.session.locale());
            let ph = cat.translate("dialogs.masterTemplate.templatePathPlaceholder");
            sync_input_pair(
                ws,
                "master_template.path",
                &st.template_path,
                &ph,
                window,
                cx,
            );
            ws.dialog_host.master_apply_template = st;
            Some("master_template.path")
        }
        ActiveDialog::ConvertToMasterDocument => {
            let st = convert_master_dialog::ConvertToMasterDialogState::from_session(
                &ws.state.session,
            );
            sync_input_pair(ws, "convert_master.target_dir", &st.target_dir, "", window, cx);
            sync_input_pair(
                ws,
                "convert_master.master_name",
                &st.master_filename,
                "MasterDocument.docx",
                window,
                cx,
            );
            sync_input_pair(ws, "convert_master.prefix", &st.prefix, "", window, cx);
            sync_input_pair(
                ws,
                "convert_master.subfolder",
                &st.subfolder_name,
                "subdocuments",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "convert_master.interval_pages",
                &st.fixed_interval_text,
                "15",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "convert_master.go_to_page",
                &st.go_to_page_text,
                "1",
                window,
                cx,
            );
            ws.dialog_host.convert_master = st;
            Some("convert_master.target_dir")
        }
        ActiveDialog::ColorPicker => {
            let cp = ws.dialog_host.color_picker.clone();
            sync_input_pair(ws, "cp.hex", &cp.hex_text, "#4472C4", window, cx);
            sync_input_pair(ws, "cp.r", &cp.r_text, "68", window, cx);
            sync_input_pair(ws, "cp.g", &cp.g_text, "114", window, cx);
            sync_input_pair(ws, "cp.b", &cp.b_text, "196", window, cx);
            sync_input_pair(ws, "cp.h", &cp.h_text, "218", window, cx);
            sync_input_pair(ws, "cp.s", &cp.s_text, "52", window, cx);
            sync_input_pair(ws, "cp.l", &cp.l_text, "52", window, cx);
            Some("cp.hex")
        }
        ActiveDialog::EditionAction => {
            edition_action_dialog::sync_edition_action_inputs(ws, window, cx)
        }
    }
}

fn prepare_formatting_and_insert_dialog(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    let sys = ws.state.measurement_system;
    let unit = sys.default_length_unit();
    match dialog {
        ActiveDialog::Font => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::Font);
            let st = if preserve {
                ws.dialog_host.font.clone()
            } else {
                let mut fresh =
                    formatting_dialogs::FontDialogState::from_session(&ws.state.session);
                fresh.refresh_capabilities(&mut ws.state.session);
                fresh
            };
            sync_input_pair(ws, "font.family", &st.family, "Calibri", window, cx);
            sync_input_pair(ws, "font.size", &st.size_pt_text, "11 pt", window, cx);
            sync_input_pair(
                ws,
                "font.letter_spacing",
                &st.letter_spacing_text,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(ws, "font.position", &st.position_text, "0 pt", window, cx);
            sync_input_pair(ws, "font.color", &st.color_hex, "auto", window, cx);
            sync_input_pair(
                ws,
                "font.char_scale",
                &st.char_scale_pct_text,
                "100%",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "font.kerning_min",
                &st.kerning_min_pt_text,
                "0 pt",
                window,
                cx,
            );
            ws.dialog_host.font = st;
            Some("font.family")
        }
        ActiveDialog::Paragraph | ActiveDialog::Tabs => {
            let preserve = ws.dialog_host.pending_preserve_dialog.take() == Some(dialog);
            let mut st = if preserve {
                ws.dialog_host.paragraph.clone()
            } else {
                formatting_dialogs::ParagraphDialogState::from_session_with_system(
                    &ws.state.session,
                    sys,
                )
            };
            if let Some(tab) = ws.dialog_host.pending_paragraph_tab.take() {
                st.active_tab = tab;
            } else if dialog == ActiveDialog::Tabs && !preserve {
                st.active_tab = formatting_dialogs::ParagraphDialogTab::Tabs;
            }
            if let Some(tab_pt) = ws.dialog_host.pending_tab_stop_pt.take() {
                st.tabs.position_pt_text = format_length(tab_pt, st.tabs.unit());
            }
            let zero_u = format_length(0.0, unit);
            let def_special = format_length(36.0, unit);
            let line_ph = if st.line_rule == "auto" {
                "1.15"
            } else {
                "14 pt"
            };
            sync_input_pair(
                ws,
                "para.left",
                &st.left_indent_pt_text,
                &zero_u,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.right",
                &st.right_indent_pt_text,
                &zero_u,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.special",
                &st.special_by_pt_text,
                &def_special,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.before",
                &st.space_before_pt_text,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.after",
                &st.space_after_pt_text,
                "8 pt",
                window,
                cx,
            );
            sync_input_pair(ws, "para.line", &st.line_value_text, line_ph, window, cx);
            sync_input_pair(
                ws,
                "para.font_family",
                &st.font.family,
                "Calibri",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.font_size",
                &st.font.size_pt_text,
                "11 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.font_ls",
                &st.font.letter_spacing_text,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.font_pos",
                &st.font.position_text,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.font_color",
                &st.font.color_hex,
                "auto",
                window,
                cx,
            );
            let bdr_w = format_length(f64::from(st.borders.width_eighths_pt) / 8.0, LengthUnit::Pt);
            sync_input_pair(ws, "para.bdr_width", &bdr_w, "0.75 pt", window, cx);
            sync_input_pair(
                ws,
                "para.bdr_color",
                &st.borders.color_hex,
                "000000",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.bdr_shading",
                &st.borders.shading_fill_hex,
                "clear",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.tab_pos",
                &st.tabs.position_pt_text,
                &def_special,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.tab_default",
                &st.default_tab_stop_text,
                &def_special,
                window,
                cx,
            );
            sync_input_pair(ws, "para.pad_top", &st.pad_top_pt_text, "0 pt", window, cx);
            sync_input_pair(
                ws,
                "para.pad_bottom",
                &st.pad_bottom_pt_text,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.pad_left",
                &st.pad_left_pt_text,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.pad_right",
                &st.pad_right_pt_text,
                "0 pt",
                window,
                cx,
            );
            ws.dialog_host.paragraph = st;
            if ws.dialog_host.paragraph.active_tab == formatting_dialogs::ParagraphDialogTab::Tabs {
                Some("para.tab_pos")
            } else {
                Some("para.left")
            }
        }
        ActiveDialog::BordersAndShading => {
            let preserve = ws.dialog_host.pending_preserve_dialog.take()
                == Some(ActiveDialog::BordersAndShading);
            let st = if preserve {
                ws.dialog_host.borders.clone()
            } else {
                formatting_dialogs::BordersShadingDialogState::from_session(&ws.state.session)
            };
            let width_str = format_length(f64::from(st.width_eighths_pt) / 8.0, LengthUnit::Pt);
            sync_input_pair(ws, "borders.width", &width_str, "0.75 pt", window, cx);
            sync_input_pair(ws, "borders.color", &st.color_hex, "000000", window, cx);
            sync_input_pair(
                ws,
                "borders.shading",
                &st.shading_fill_hex,
                "clear",
                window,
                cx,
            );
            ws.dialog_host.borders = st;
            Some("borders.color")
        }
        ActiveDialog::PageBorders => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::PageBorders);
            let st = if preserve {
                ws.dialog_host.page_borders.clone()
            } else {
                formatting_dialogs::PageBordersDialogState::from_session(&ws.state.session)
            };
            let width_str = format_length(f64::from(st.width_eighths_pt) / 8.0, LengthUnit::Pt);
            sync_input_pair(ws, "page_borders.width", &width_str, "0.75 pt", window, cx);
            sync_input_pair(
                ws,
                "page_borders.color",
                &st.color_hex,
                "000000",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "page_borders.space",
                &st.space_pt_text,
                "24 pt",
                window,
                cx,
            );
            ws.dialog_host.page_borders = st;
            Some("page_borders.color")
        }
        ActiveDialog::PageSetup => {
            let st = formatting_dialogs::PageSetupDialogState::from_session_with_system(
                &ws.state.session,
                sys,
            );
            let w_ph = format_length(612.0, unit);
            let h_ph = format_length(792.0, unit);
            let m_ph = format_length(72.0, unit);
            let g_ph = format_length(0.0, unit);
            let cs_ph = format_length(36.0, unit);
            sync_input_pair(ws, "page.width", &st.width_in_text, &w_ph, window, cx);
            sync_input_pair(ws, "page.height", &st.height_in_text, &h_ph, window, cx);
            sync_input_pair(ws, "page.m_top", &st.margin_top_in_text, &m_ph, window, cx);
            sync_input_pair(
                ws,
                "page.m_bottom",
                &st.margin_bottom_in_text,
                &m_ph,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "page.m_left",
                &st.margin_left_in_text,
                &m_ph,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "page.m_right",
                &st.margin_right_in_text,
                &m_ph,
                window,
                cx,
            );
            sync_input_pair(ws, "page.gutter", &st.gutter_text, &g_ph, window, cx);
            sync_input_pair(
                ws,
                "page.cols_count",
                &st.columns_count_text,
                "1",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "page.cols_space",
                &st.columns_space_text,
                &cs_ph,
                window,
                cx,
            );
            ws.dialog_host.page_setup = st;
            Some("page.m_top")
        }
        ActiveDialog::TableProperties => {
            let preserve = ws.dialog_host.pending_preserve_dialog.take()
                == Some(ActiveDialog::TableProperties);
            let st = if preserve {
                ws.dialog_host.table_props.clone()
            } else {
                formatting_dialogs::TablePropertiesDialogState::from_session_with_system(
                    &ws.state.session,
                    sys,
                )
            };
            let tw_ph = format_length(468.0, unit);
            sync_input_pair(
                ws,
                "table.width",
                &st.table_width_pt_text,
                &tw_ph,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "table.cell_fill",
                &st.cell_fill_hex,
                "clear",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "table.col_widths",
                &st.column_widths_pt_text,
                "",
                window,
                cx,
            );
            for (key, txt, ph) in [
                ("table.indent", &st.table_indent_pt_text, "0 cm"),
                ("table.cell_spacing", &st.cell_spacing_text, "0 cm"),
                ("table.def_mar_top", &st.def_mar_top_text, "0 cm"),
                ("table.def_mar_left", &st.def_mar_left_text, "0.19 cm"),
                ("table.def_mar_bottom", &st.def_mar_bottom_text, "0 cm"),
                ("table.def_mar_right", &st.def_mar_right_text, "0.19 cm"),
                ("table.row_height", &st.row_height_text, "0.5 cm"),
                ("table.col_width", &st.col_width_text, "3 cm"),
                ("table.cell_width", &st.cell_width_text, "3 cm"),
                ("table.cell_mar_top", &st.cell_mar_top_text, "0 cm"),
                ("table.cell_mar_left", &st.cell_mar_left_text, "0.19 cm"),
                ("table.cell_mar_bottom", &st.cell_mar_bottom_text, "0 cm"),
                ("table.cell_mar_right", &st.cell_mar_right_text, "0.19 cm"),
                ("table.pos_x", &st.pos_x_text, "0 cm"),
                ("table.pos_y", &st.pos_y_text, "0 cm"),
                ("table.pos_top", &st.pos_dist_top_text, "0 cm"),
                ("table.pos_left", &st.pos_dist_left_text, "0.32 cm"),
                ("table.pos_bottom", &st.pos_dist_bottom_text, "0 cm"),
                ("table.pos_right", &st.pos_dist_right_text, "0.32 cm"),
                ("table.alt_title", &st.alt_title, ""),
                ("table.alt_description", &st.alt_description, ""),
            ] {
                sync_input_pair(ws, key, txt, ph, window, cx);
            }
            sync_input_pair(
                ws,
                "table.insert_cols",
                &ws.dialog_host.insert_table.cols_text.clone(),
                "3",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "table.insert_rows",
                &ws.dialog_host.insert_table.rows_text.clone(),
                "3",
                window,
                cx,
            );
            let has_table = st.has_table;
            ws.dialog_host.table_props = st;
            if has_table {
                Some("table.width")
            } else {
                Some("table.insert_cols")
            }
        }
        ActiveDialog::InsertTable => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::InsertTable);
            if !preserve {
                ws.dialog_host.insert_table =
                    formatting_dialogs::InsertTableDialogState::from_system(sys);
                ws.dialog_host.insert_table_error = None;
            }
            let cols = ws.dialog_host.insert_table.cols_text.clone();
            let rows = ws.dialog_host.insert_table.rows_text.clone();
            let width_s = ws.dialog_host.insert_table.width_pt_text.clone();
            let width_ph = format_length(468.0, unit);
            sync_input_pair(ws, "table.insert_cols", &cols, "3", window, cx);
            sync_input_pair(ws, "table.insert_rows", &rows, "3", window, cx);
            sync_input_pair(ws, "table.insert_width", &width_s, &width_ph, window, cx);
            Some("table.insert_cols")
        }
        ActiveDialog::SplitCell => {
            let st = formatting_dialogs::SplitCellDialogState::default();
            sync_input_pair(ws, "table.split_cols", &st.cols_text, "2", window, cx);
            sync_input_pair(ws, "table.split_rows", &st.rows_text, "1", window, cx);
            ws.dialog_host.split_cell = st;
            Some("table.split_cols")
        }
        ActiveDialog::TableFormula => {
            let st = formatting_dialogs::TableFormulaDialogState::from_session(&ws.state.session);
            let fmt_ph = formatting_dialogs::locale_table_formula_formats(&st.lang_tag)
                .into_iter()
                .nth(1)
                .map_or_else(|| "#,##0.00".to_owned(), |(v, _)| v);
            sync_input_pair(
                ws,
                "table.formula_expr",
                &st.formula_text,
                "=SUM(ABOVE)",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "table.formula_format",
                &st.number_format,
                &fmt_ph,
                window,
                cx,
            );
            ws.dialog_host.table_formula = st;
            Some("table.formula_expr")
        }
        ActiveDialog::TableSort => {
            ws.dialog_host.table_sort =
                formatting_dialogs::TableSortDialogState::from_session(&ws.state.session);
            None
        }
        ActiveDialog::ConvertTextTable { table_to_text } => {
            let st = formatting_dialogs::ConvertTextTableDialogState::from_session(
                &ws.state.session,
                table_to_text,
            );
            sync_input_pair(
                ws,
                "table.convert_custom_sep",
                &st.custom_char_text,
                ";",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "table.convert_cols",
                &st.column_count_text,
                "1",
                window,
                cx,
            );
            ws.dialog_host.convert_text_table = st;
            if table_to_text {
                None
            } else {
                Some("table.convert_cols")
            }
        }
        ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize => prepare_image_inputs(ws, dialog, sys, window, cx),
        ActiveDialog::CompressImage => {
            let st = formatting_dialogs::CompressImageDialogState::from_session(&ws.state.session);
            sync_input_pair(
                ws,
                "compress.custom_ppi",
                &st.custom_ppi_text,
                "150",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "compress.quality",
                &st.jpeg_quality_text,
                "85",
                window,
                cx,
            );
            ws.dialog_host.compress_image = st;
            Some("compress.quality")
        }
        ActiveDialog::InsertShape => {
            ws.dialog_host.insert_shape = formatting_dialogs::InsertShapeDialogState {
                active_section: formatting_dialogs::InsertShapeSection::default_for_recent(
                    !ws.state.settings.recent_shapes.is_empty(),
                ),
                ..Default::default()
            };
            None
        }
        ActiveDialog::ShapeProperties => {
            let st =
                formatting_dialogs::ShapePropertiesDialogState::from_session(&ws.state.session);
            sync_input_pair(
                ws,
                "shape.fill_hex",
                &st.fill_hex_text,
                "4F81BD",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "shape.stroke_hex",
                &st.stroke_hex_text,
                "2F5597",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "shape.stroke_width",
                &st.stroke_width_pt_text,
                "1 pt",
                window,
                cx,
            );
            sync_input_pair(ws, "shape.body_text", &st.body_text, "", window, cx);
            sync_input_pair(
                ws,
                "shape.margin_l",
                &st.margin_left_pt_text,
                "7.2 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "shape.margin_t",
                &st.margin_top_pt_text,
                "3.6 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "shape.margin_r",
                &st.margin_right_pt_text,
                "7.2 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "shape.margin_b",
                &st.margin_bottom_pt_text,
                "3.6 pt",
                window,
                cx,
            );
            ws.dialog_host.shape_properties = st;
            Some("shape.body_text")
        }
        ActiveDialog::SmartArt => {
            ws.dialog_host.release_smartart_preview();
            let st = formatting_dialogs::SmartArtDialogState::from_session(&ws.state.session);
            sync_input_pair(
                ws,
                "smartart.node_label",
                &st.selected_label_text,
                "",
                window,
                cx,
            );
            ws.dialog_host.smart_art = st;
            ws.refresh_smartart_dialog_preview();
            Some("smartart.node_label")
        }
        ActiveDialog::InsertBarcode => {
            ws.dialog_host.release_barcode_preview();
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::InsertBarcode);
            if !preserve {
                ws.dialog_host.barcode =
                    formatting_dialogs::BarcodeDialogState::from_session_with_system(
                        &ws.state.session,
                        sys,
                    );
            }
            ws.dialog_host.syncing_barcode_fields = true;
            let payload = ws.dialog_host.barcode.payload.clone();
            let fg = ws.dialog_host.barcode.fg_hex_text.clone();
            let bg = ws.dialog_host.barcode.bg_hex_text.clone();
            let w_str = ws.dialog_host.barcode.width_pt_text.clone();
            let h_str = ws.dialog_host.barcode.height_pt_text.clone();
            let w_ph = format_length(144.0, unit);
            sync_input_pair(ws, "barcode.payload", &payload, "", window, cx);
            sync_input_pair(ws, "barcode.fg_hex", &fg, "000000", window, cx);
            sync_input_pair(ws, "barcode.bg_hex", &bg, "FFFFFF", window, cx);
            sync_input_pair(ws, "barcode.width", &w_str, &w_ph, window, cx);
            sync_input_pair(ws, "barcode.height", &h_str, &w_ph, window, cx);
            ws.dialog_host.syncing_barcode_fields = false;
            ws.refresh_barcode_dialog_preview();
            Some("barcode.payload")
        }
        ActiveDialog::InsertMediaOle => {
            let default_tab = ws
                .dialog_host
                .pending_media_ole_tab
                .take()
                .unwrap_or_default();
            let st = formatting_dialogs::MediaOleDialogState::from_session(
                &ws.state.session,
                default_tab,
            );
            let ole_p = st.ole_path.clone();
            let med_p = st.media_path.clone();
            let post_p = st.poster_path.clone();
            let url_v = st.online_url.clone();
            let lbl_v = st.display_label.clone();
            let active_tab = st.active_tab;
            ws.dialog_host.media_ole = st;
            sync_input_pair(ws, "media_ole.ole_path", &ole_p, "", window, cx);
            sync_input_pair(ws, "media_ole.media_path", &med_p, "", window, cx);
            sync_input_pair(ws, "media_ole.poster_path", &post_p, "", window, cx);
            sync_input_pair(ws, "media_ole.online_url", &url_v, "https://", window, cx);
            sync_input_pair(ws, "media_ole.label", &lbl_v, "", window, cx);
            Some(match active_tab {
                formatting_dialogs::MediaOleTab::Ole => "media_ole.ole_path",
                formatting_dialogs::MediaOleTab::Media => "media_ole.media_path",
                formatting_dialogs::MediaOleTab::Online => "media_ole.online_url",
            })
        }
        ActiveDialog::ContentControl => prepare_content_control_dialog(ws, window, cx),
        ActiveDialog::Hyperlink => {
            let st = formatting_dialogs::HyperlinkDialogState::from_session(&ws.state.session);
            let cat = catalog(ws.state.session.locale());
            sync_input_pair(
                ws,
                "hyperlink.text",
                &st.text,
                &cat.translate("hyperlinkPopup.displayTextPlaceholder"),
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyperlink.url",
                &st.url,
                &cat.translate("hyperlinkPopup.urlPlaceholder"),
                window,
                cx,
            );
            sync_input_pair(ws, "hyperlink.anchor", &st.anchor, "", window, cx);
            sync_input_pair(ws, "hyperlink.tip", &st.tooltip, "", window, cx);
            ws.dialog_host.hyperlink = st;
            Some("hyperlink.url")
        }
        ActiveDialog::Bookmark => {
            let st = formatting_dialogs::BookmarkDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "bookmark.name", &st.name, "", window, cx);
            ws.dialog_host.bookmark = st;
            Some("bookmark.name")
        }
        ActiveDialog::Equation => {
            ws.dialog_host.release_equation_preview();
            let target_id = ws.dialog_host.pending_equation_id.take();
            let template_slot = ws.dialog_host.pending_equation_slot.take();
            let st = formatting_dialogs::EquationDialogState::from_session(
                &mut ws.state.session,
                target_id,
                template_slot,
            );
            let ph =
                catalog(ws.state.session.locale()).translate("dialogs.equation.latexPlaceholder");
            ws.dialog_host.equation = st;
            ws.dialog_host.syncing_equation_text = true;
            let val = ws.dialog_host.equation.source_text.clone();
            sync_input_pair(ws, "equation.text", &val, &ph, window, cx);
            ws.dialog_host.syncing_equation_text = false;
            ws.refresh_equation_dialog_preview();
            Some("equation.text")
        }
        ActiveDialog::Watermark => {
            let st = formatting_dialogs::WatermarkDialogState::default();
            sync_input_pair(ws, "watermark.text", &st.text, "CONFIDENTIAL", window, cx);
            sync_input_pair(ws, "watermark.font", &st.font_family, "Calibri", window, cx);
            sync_input_pair(ws, "watermark.color", &st.color_hex, "808080", window, cx);
            sync_input_pair(ws, "watermark.pic_path", &st.picture_path, "", window, cx);
            sync_input_pair(
                ws,
                "watermark.pic_scale",
                &st.picture_scale_pct,
                "auto",
                window,
                cx,
            );
            ws.dialog_host.watermark = st;
            Some("watermark.text")
        }
        ActiveDialog::DropCap => {
            let st = formatting_dialogs::DropCapDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "dropcap.font", &st.font_family, "Calibri", window, cx);
            sync_input_pair(ws, "dropcap.lines", &st.lines_text, "3", window, cx);
            sync_input_pair(ws, "dropcap.chars", &st.char_count_text, "1", window, cx);
            sync_input_pair(
                ws,
                "dropcap.distance",
                &st.distance_pt_text,
                "0 pt",
                window,
                cx,
            );
            ws.dialog_host.drop_cap = st;
            Some("dropcap.font")
        }
        ActiveDialog::LineNumbers => {
            let st = formatting_dialogs::LineNumbersDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "ln.start", &st.start_at_text, "1", window, cx);
            sync_input_pair(ws, "ln.count_by", &st.count_by_text, "1", window, cx);
            sync_input_pair(
                ws,
                "ln.distance",
                &st.from_text_pt_text,
                "18 pt",
                window,
                cx,
            );
            ws.dialog_host.line_numbers = st;
            Some("ln.start")
        }
        ActiveDialog::MultilevelList => {
            let st = formatting_dialogs::MultilevelListDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "ml.lvl_text", &st.lvl_text_input, "%1", window, cx);
            sync_input_pair(ws, "ml.start", &st.start_at_text, "1", window, cx);
            sync_input_pair(ws, "ml.left", &st.left_indent_pt_text, "18 pt", window, cx);
            sync_input_pair(
                ws,
                "ml.hanging",
                &st.hanging_indent_pt_text,
                "18 pt",
                window,
                cx,
            );
            sync_input_pair(ws, "ml.style_name", &st.list_style_name, "", window, cx);
            ws.dialog_host.multilevel_list = st;
            Some("ml.lvl_text")
        }
        ActiveDialog::Caption => {
            let st = formatting_dialogs::CaptionDialogState::from_session(&mut ws.state.session);
            sync_input_pair(ws, "cap.custom_label", &st.custom_label, "", window, cx);
            sync_input_pair(ws, "cap.text", &st.caption_text, "", window, cx);
            ws.dialog_host.caption = st;
            Some("cap.text")
        }
        ActiveDialog::TableOfFigures => {
            ws.dialog_host.table_of_figures =
                formatting_dialogs::TableOfFiguresDialogState::from_session(&mut ws.state.session);
            None
        }
        ActiveDialog::CrossReference => {
            ws.dialog_host.cross_reference =
                formatting_dialogs::CrossReferenceDialogState::from_session(&mut ws.state.session);
            None
        }
        ActiveDialog::MarkIndexEntry => {
            let st = formatting_dialogs::MarkIndexEntryDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "mark_index.main", &st.main_entry, "", window, cx);
            sync_input_pair(ws, "mark_index.sub", &st.sub_entry, "", window, cx);
            sync_input_pair(
                ws,
                "mark_index.cross_ref",
                &st.cross_ref_text,
                "See ",
                window,
                cx,
            );
            ws.dialog_host.mark_index_entry = st;
            Some("mark_index.main")
        }
        ActiveDialog::MarkTocEntry => {
            let st = formatting_dialogs::MarkTocEntryDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "mark_toc.entry", &st.entry_text, "", window, cx);
            sync_input_pair(ws, "mark_toc.identifier", &st.identifier, "C", window, cx);
            ws.dialog_host.mark_toc_entry = st;
            Some("mark_toc.entry")
        }
        ActiveDialog::InsertIndex => {
            let st =
                formatting_dialogs::InsertIndexDialogState::from_session(&mut ws.state.session);
            sync_input_pair(ws, "index.columns", &st.columns_text, "2", window, cx);
            ws.dialog_host.insert_index = st;
            Some("index.columns")
        }
        ActiveDialog::ManageSources => {
            let st = formatting_dialogs::ManageSourcesDialogState::from_session(&ws.state.session);
            sync_manage_sources_inputs_pair(ws, &st, window, cx);
            let focus_key = if st.sources.is_empty() {
                "bib.tag"
            } else {
                "bib.search"
            };
            ws.dialog_host.manage_sources = st;
            Some(focus_key)
        }
        ActiveDialog::InsertCitation => {
            let st =
                formatting_dialogs::InsertCitationDialogState::from_session(&mut ws.state.session);
            sync_input_pair(ws, "cite.search", &st.search_query, "", window, cx);
            sync_input_pair(ws, "cite.pages", &st.pages, "12-15", window, cx);
            ws.dialog_host.insert_citation = st;
            Some("cite.search")
        }
        ActiveDialog::MasterDocument => {
            if ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::MasterDocument) {
                ws.dialog_host
                    .master_document
                    .refresh_from_session(&ws.state.session, None);
            } else {
                ws.dialog_host.master_document =
                    formatting_dialogs::MasterDocumentDialogState::from_session(&ws.state.session);
            }
            None
        }
        _ => None,
    }
}

fn prepare_content_control_dialog(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    let force_insert = ws.dialog_host.pending_content_control_insert;
    ws.dialog_host.pending_content_control_insert = false;
    let edit_id = if force_insert {
        None
    } else {
        crate::ui::canvas_interaction::active_sdt_for_session(&ws.state.session)
    };
    let st =
        formatting_dialogs::ContentControlDialogState::from_session(&ws.state.session, edit_id);
    let pairs = [
        ("cc.alias", st.alias.clone(), ""),
        ("cc.tag", st.tag.clone(), ""),
        ("cc.placeholder", st.placeholder.clone(), ""),
        ("cc.tab_index", st.tab_index_text.clone(), ""),
        ("cc.item_display", st.item_display_input.clone(), ""),
        ("cc.item_value", st.item_value_input.clone(), ""),
        ("cc.date_format", st.date_format.clone(), "YYYY-MM-DD"),
        ("cc.date_locale", st.date_locale.clone(), "en-US"),
        ("cc.picture_path", st.picture_path.clone(), ""),
        ("cc.picture_alt", st.picture_alt.clone(), ""),
        ("cc.val_min", st.val_min_text.clone(), ""),
        ("cc.val_max", st.val_max_text.clone(), ""),
        ("cc.val_pattern", st.val_pattern.clone(), ""),
        ("cc.val_message", st.val_message.clone(), ""),
        ("cc.sample", st.sample_value.clone(), ""),
    ];
    ws.dialog_host.content_control = st;
    for (key, val, ph) in pairs {
        sync_input_pair(ws, key, &val, ph, window, cx);
    }
    Some("cc.alias")
}

fn apply_content_control_input(
    st: &mut formatting_dialogs::ContentControlDialogState,
    key: &str,
    val: String,
) {
    match key {
        "cc.alias" => st.alias = val,
        "cc.tag" => st.tag = val,
        "cc.placeholder" => st.placeholder = val,
        "cc.tab_index" => st.tab_index_text = val,
        "cc.item_display" => st.item_display_input = val,
        "cc.item_value" => st.item_value_input = val,
        "cc.date_format" => st.date_format = val,
        "cc.date_locale" => st.date_locale = val,
        "cc.picture_path" => st.picture_path = val,
        "cc.picture_alt" => st.picture_alt = val,
        "cc.val_min" => st.val_min_text = val,
        "cc.val_max" => st.val_max_text = val,
        "cc.val_pattern" => st.val_pattern = val,
        "cc.val_message" => st.val_message = val,
        "cc.sample" => st.sample_value = val,
        _ => {}
    }
}

fn sync_manage_sources_inputs_pair(
    ws: &mut AppWorkspaceView,
    st: &formatting_dialogs::ManageSourcesDialogState,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    sync_input_pair(ws, "bib.search", &st.search_query, "", window, cx);
    sync_input_pair(ws, "bib.tag", &st.tag, "Knuth97", window, cx);
    sync_input_pair(ws, "bib.title", &st.title, "", window, cx);
    sync_input_pair(ws, "bib.first", &st.author_first, "", window, cx);
    sync_input_pair(ws, "bib.middle", &st.author_middle, "", window, cx);
    sync_input_pair(ws, "bib.last", &st.author_last, "", window, cx);
    sync_input_pair(ws, "bib.corporate", &st.corporate_author, "", window, cx);
    sync_input_pair(ws, "bib.year", &st.year, "2024", window, cx);
    sync_input_pair(ws, "bib.publisher", &st.publisher, "", window, cx);
    sync_input_pair(ws, "bib.city", &st.city, "", window, cx);
    sync_input_pair(ws, "bib.journal", &st.journal_name, "", window, cx);
    sync_input_pair(ws, "bib.volume", &st.volume, "", window, cx);
    sync_input_pair(ws, "bib.issue", &st.issue, "", window, cx);
    sync_input_pair(ws, "bib.pages", &st.pages, "", window, cx);
    sync_input_pair(ws, "bib.url", &st.url, "https://", window, cx);
    sync_input_pair(ws, "bib.doi", &st.doi, "", window, cx);
    sync_input_pair(ws, "bib.access_date", &st.access_date, "", window, cx);
}

fn prepare_image_inputs(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    sys: MeasurementSystem,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    let mut st =
        formatting_dialogs::ImageDialogState::from_session_with_system(&ws.state.session, sys);
    if dialog == ActiveDialog::ShapeResize {
        st.is_shape = true;
    }
    st.tab = if st.is_shape {
        formatting_dialogs::ImageDialogTab::SizeAndWrap
    } else {
        match dialog {
            ActiveDialog::ImageCrop => formatting_dialogs::ImageDialogTab::Crop,
            ActiveDialog::ImageProperties => formatting_dialogs::ImageDialogTab::Metadata,
            _ => formatting_dialogs::ImageDialogTab::SizeAndWrap,
        }
    };
    let dim_ph = format_length(144.0, st.unit.to_length_unit());
    ws.dialog_host.syncing_image_dimensions = true;
    sync_input_pair(ws, "image.width", &st.width_pt_text, &dim_ph, window, cx);
    sync_input_pair(ws, "image.height", &st.height_pt_text, &dim_ph, window, cx);
    ws.dialog_host.syncing_image_dimensions = false;
    sync_input_pair(ws, "image.rot", &st.rotation_deg_text, "0°", window, cx);
    sync_input_pair(ws, "image.crop_l", &st.crop_left_pct_text, "0%", window, cx);
    sync_input_pair(ws, "image.crop_t", &st.crop_top_pct_text, "0%", window, cx);
    sync_input_pair(
        ws,
        "image.crop_r",
        &st.crop_right_pct_text,
        "0%",
        window,
        cx,
    );
    sync_input_pair(
        ws,
        "image.crop_b",
        &st.crop_bottom_pct_text,
        "0%",
        window,
        cx,
    );
    sync_input_pair(ws, "image.alt", &st.alt_text, "", window, cx);
    sync_input_pair(ws, "image.title", &st.title, "", window, cx);
    sync_input_pair(ws, "image.link", &st.hyperlink, "", window, cx);
    let focus_key = match st.tab {
        formatting_dialogs::ImageDialogTab::Crop => "image.crop_l",
        formatting_dialogs::ImageDialogTab::Metadata => "image.alt",
        formatting_dialogs::ImageDialogTab::SizeAndWrap => "image.width",
    };
    ws.dialog_host.image = st;
    Some(focus_key)
}

fn prepare_style_dialog(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    match dialog {
        ActiveDialog::NewStyle => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::NewStyle);
            let st = if preserve {
                ws.dialog_host.new_style.clone()
            } else {
                style_dialogs::NewStyleDialogState::from_session(&ws.state.session)
            };
            sync_input_pair(ws, "style.new_name", &st.name, "", window, cx);
            sync_input_pair(ws, "style.new_id", &st.style_id, "", window, cx);
            sync_input_pair(ws, "style.new_size", &st.font_size_pt, "11 pt", window, cx);
            sync_input_pair(
                ws,
                "style.new_before",
                &st.space_before_pt,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "style.new_after",
                &st.space_after_pt,
                "8 pt",
                window,
                cx,
            );
            let ph = catalog(ws.state.session.locale()).translate("stylesDialog.searchPlaceholder");
            sync_input_pair(
                ws,
                "style.new_parent_search",
                &st.parent_search_query,
                &ph,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "style.new_next_search",
                &st.next_style_search_query,
                &ph,
                window,
                cx,
            );
            ws.dialog_host.new_style = st;
            Some("style.new_name")
        }
        ActiveDialog::ModifyStyle => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::ModifyStyle);
            let target = ws
                .pending_dialog_style_id
                .take()
                .or_else(|| ws.dialog_host.manage_styles.selected_style_id.clone());
            let st = if preserve {
                ws.dialog_host.modify_style.clone()
            } else {
                style_dialogs::ModifyStyleDialogState::from_session(
                    &ws.state.session,
                    target.as_deref(),
                )
            };
            let ph = catalog(ws.state.session.locale()).translate("stylesDialog.searchPlaceholder");
            sync_input_pair(
                ws,
                "style.mod_search",
                &st.style_search_query,
                &ph,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "style.mod_base_search",
                &st.based_on_search_query,
                &ph,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "style.mod_next_search",
                &st.next_style_search_query,
                &ph,
                window,
                cx,
            );
            ws.dialog_host.modify_style = st;
            for key in [
                "style.mod_name",
                "style.mod_size",
                "style.mod_before",
                "style.mod_after",
            ] {
                let _ = ensure_dialog_input(ws, key, "", window, cx);
            }
            ws.dialog_host.sync_modify_style_inputs(window, cx);
            Some("style.mod_name")
        }
        ActiveDialog::ManageStyles => {
            let st = style_dialogs::ManageStylesDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "style.rename", &st.rename_text, "", window, cx);
            ws.dialog_host.manage_styles = st;
            ws.dialog_host.templates = proofing_templates::TemplatesDialogState::from_session(
                &ws.state.session,
                &ws.state.profile,
            );
            Some("style.rename")
        }
        ActiveDialog::TableStyle => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::TableStyle);
            let target = ws.pending_dialog_style_id.take();
            let st = if preserve {
                ws.dialog_host.table_style.clone()
            } else {
                style_dialogs::TableStyleDialogState::from_session(
                    &ws.state.session,
                    target.as_deref(),
                )
            };
            ws.dialog_host.table_style = st;
            for (key, ph) in [
                ("tstyle.fill", "clear"),
                ("tstyle.tbl_fill", "clear"),
                ("tstyle.border_color", "000000"),
                ("tstyle.text_color", "auto"),
                ("tstyle.row_band", "1"),
                ("tstyle.col_band", "1"),
                ("tstyle.new_name", ""),
            ] {
                let _ = ensure_dialog_input(ws, key, ph, window, cx);
            }
            ws.dialog_host.sync_table_style_inputs(window, cx);
            Some("tstyle.fill")
        }
        _ => None,
    }
}

fn prepare_proofing_dialog(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    match dialog {
        ActiveDialog::Spelling => {
            let st = proofing_templates::SpellingDialogState::from_session(&mut ws.state.session);
            sync_input_pair(
                ws,
                "proof.replacement",
                &st.replacement_text,
                "",
                window,
                cx,
            );
            ws.dialog_host.spelling = st;
            Some("proof.replacement")
        }
        ActiveDialog::Compliance => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::Compliance);
            if preserve {
                ws.dialog_host
                    .compliance
                    .refresh_from_session(&mut ws.state.session);
            } else {
                ws.dialog_host.compliance =
                    compliance_dialog::ComplianceDialogState::from_session(&mut ws.state.session);
            }
            None
        }
        ActiveDialog::ComplianceCorrect => {
            let _ = ws.dialog_host.pending_preserve_dialog.take();
            let rep = ws.dialog_host.compliance_correct.replacement_text.clone();
            sync_input_pair(ws, "compliance.replacement", &rep, "", window, cx);
            Some("compliance.replacement")
        }
        ActiveDialog::LanguagesOverview => {
            let _ = ws.dialog_host.pending_preserve_dialog.take();
            ws.dialog_host.languages_overview =
                languages_overview_dialog::LanguagesOverviewDialogState::from_session(
                    &mut ws.state.session,
                );
            None
        }
        ActiveDialog::Thesaurus => {
            let cat = catalog(ws.state.session.locale());
            let st = proofing_templates::ThesaurusDialogState::from_session(&mut ws.state.session);
            sync_input_pair(
                ws,
                "thesaurus.query",
                &st.query_text,
                &cat.translate("dialogs.thesaurus.wordLabel"),
                window,
                cx,
            );
            ws.dialog_host.thesaurus = st;
            Some("thesaurus.query")
        }
        ActiveDialog::Hyphenation => {
            let st = proofing_templates::HyphenationDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "hyph.zone", &st.zone_pt_text, "18 pt", window, cx);
            sync_input_pair(
                ws,
                "hyph.consecutive",
                &st.consecutive_limit_text,
                "0",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyph.min_word",
                &st.min_word_length_text,
                "5",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyph.min_leading",
                &st.min_leading_chars_text,
                "2",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyph.min_trailing",
                &st.min_trailing_chars_text,
                "3",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyph.ws_min",
                &st.word_spacing_min_text,
                "80%",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyph.ws_desired",
                &st.word_spacing_desired_text,
                "100%",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyph.ws_max",
                &st.word_spacing_max_text,
                "133%",
                window,
                cx,
            );
            ws.dialog_host.hyphenation = st;
            Some("hyph.zone")
        }
        ActiveDialog::Language => {
            let st = proofing_templates::LanguageDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "lang.primary", &st.lang, "en-US", window, cx);
            sync_input_pair(ws, "lang.east_asia", &st.east_asia, "ja-JP", window, cx);
            sync_input_pair(ws, "lang.bidi", &st.bidi, "ar-SA", window, cx);
            ws.dialog_host.language = st;
            Some("lang.primary")
        }
        _ => None,
    }
}

fn apply_smartart_label_edit(
    view: &mut AppWorkspaceView,
    val: String,
    cx: &mut Context<AppWorkspaceView>,
) {
    if view.dialog_host.syncing_smartart_label {
        return;
    }
    view.dialog_host.smart_art.validation_error = None;
    if view.dialog_host.smart_art.set_selected_label(&val) {
        view.refresh_smartart_dialog_preview();
        cx.notify();
    }
}

fn apply_equation_text_edit(
    view: &mut AppWorkspaceView,
    val: String,
    cx: &mut Context<AppWorkspaceView>,
) {
    if view.dialog_host.syncing_equation_text || view.dialog_host.equation.source_text == val {
        return;
    }
    view.dialog_host.equation.source_text = val;
    view.dialog_host.equation.validation_error = None;
    view.refresh_equation_dialog_preview();
    cx.notify();
}

fn apply_barcode_text_edit(
    view: &mut AppWorkspaceView,
    key: &str,
    val: String,
    cx: &mut Context<AppWorkspaceView>,
) {
    if view.dialog_host.syncing_barcode_fields {
        return;
    }
    let bc = &mut view.dialog_host.barcode;
    let changed = match key {
        "barcode.payload" if bc.payload != val => {
            bc.payload = val;
            true
        }
        "barcode.fg_hex" if bc.fg_hex_text != val => {
            bc.fg_hex_text = val;
            true
        }
        "barcode.bg_hex" if bc.bg_hex_text != val => {
            bc.bg_hex_text = val;
            true
        }
        "barcode.width" if bc.width_pt_text != val => {
            bc.width_pt_text = val;
            true
        }
        "barcode.height" if bc.height_pt_text != val => {
            bc.height_pt_text = val;
            true
        }
        _ => false,
    };
    if changed {
        bc.validation_error = None;
        view.refresh_barcode_dialog_preview();
        cx.notify();
    }
}

fn sync_input_to_dialog_state(
    view: &mut AppWorkspaceView,
    key: &str,
    val: String,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let locale = view.state.session.locale();
    let mut refresh_font_caps = false;
    let mut refresh_compress_preview = false;
    let h = &mut view.dialog_host;
    match key {
        "cp.hex" | "cp.r" | "cp.g" | "cp.b" | "cp.h" | "cp.s" | "cp.l" => {
            color_picker::apply_color_picker_input_change(view, key, &val, window, cx);
            return;
        }
        "font.family" => {
            h.font.family = val;
            refresh_font_caps = true;
        }
        "font.size" => h.font.size_pt_text = val,
        "font.letter_spacing" => h.font.letter_spacing_text = val,
        "font.position" => h.font.position_text = val,
        "font.color" => h.font.color_hex = val,
        "font.char_scale" => h.font.char_scale_pct_text = val,
        "font.kerning_min" => h.font.kerning_min_pt_text = val,
        "para.left" => h.paragraph.left_indent_pt_text = val,
        "para.right" => h.paragraph.right_indent_pt_text = val,
        "para.special" => h.paragraph.special_by_pt_text = val,
        "para.before" => h.paragraph.space_before_pt_text = val,
        "para.after" => h.paragraph.space_after_pt_text = val,
        "para.line" => h.paragraph.line_value_text = val,
        "para.font_family" => {
            h.paragraph.font.family = val;
            h.paragraph.font_dirty = true;
        }
        "para.font_size" => {
            h.paragraph.font.size_pt_text = val;
            h.paragraph.font_dirty = true;
        }
        "para.font_ls" => {
            h.paragraph.font.letter_spacing_text = val;
            h.paragraph.font_dirty = true;
        }
        "para.font_pos" => {
            h.paragraph.font.position_text = val;
            h.paragraph.font_dirty = true;
        }
        "para.font_color" => {
            h.paragraph.font.color_hex = val;
            h.paragraph.font_dirty = true;
        }
        "para.bdr_width" => {
            if let Ok(pt) = eval_length_pt(&val, LengthUnit::Pt)
                && pt.is_finite()
                && pt >= 0.125
            {
                h.paragraph.borders.width_eighths_pt = (pt * 8.0).round().clamp(1.0, 255.0) as u32;
                h.paragraph.borders_dirty = true;
            }
        }
        "para.bdr_color" => {
            h.paragraph.borders.color_hex = val;
            h.paragraph.borders_dirty = true;
        }
        "para.bdr_shading" => {
            h.paragraph.borders.shading_fill_hex = val;
            h.paragraph.borders_dirty = true;
        }
        "para.tab_pos" => h.paragraph.tabs.position_pt_text = val,
        "para.tab_default" => {
            h.paragraph.default_tab_stop_text = val;
            h.paragraph.default_tab_stop_dirty = true;
        }
        "para.pad_top" => {
            h.paragraph.pad_top_pt_text = val;
            h.paragraph.paddings_dirty = true;
        }
        "para.pad_bottom" => {
            h.paragraph.pad_bottom_pt_text = val;
            h.paragraph.paddings_dirty = true;
        }
        "para.pad_left" => {
            h.paragraph.pad_left_pt_text = val;
            h.paragraph.paddings_dirty = true;
        }
        "para.pad_right" => {
            h.paragraph.pad_right_pt_text = val;
            h.paragraph.paddings_dirty = true;
        }
        "tabs.pos" => h.tabs.position_pt_text = val,
        "borders.width" => {
            if let Ok(pt) = eval_length_pt(&val, LengthUnit::Pt)
                && pt.is_finite()
                && pt >= 0.125
            {
                h.borders.width_eighths_pt = (pt * 8.0).round().clamp(1.0, 255.0) as u32;
            }
        }
        "borders.color" => h.borders.color_hex = val,
        "borders.shading" => h.borders.shading_fill_hex = val,
        "page_borders.width" => {
            if let Ok(pt) = eval_length_pt(&val, LengthUnit::Pt)
                && pt.is_finite()
                && pt >= 0.125
            {
                h.page_borders.width_eighths_pt = (pt * 8.0).round().clamp(1.0, 255.0) as u32;
            }
        }
        "page_borders.color" => h.page_borders.color_hex = val,
        "page_borders.space" => h.page_borders.space_pt_text = val,
        "page.width" => {
            h.page_setup.width_in_text = val;
            h.page_setup.preset = "custom".to_owned();
        }
        "page.height" => {
            h.page_setup.height_in_text = val;
            h.page_setup.preset = "custom".to_owned();
        }
        "page.m_top" => h.page_setup.margin_top_in_text = val,
        "page.m_bottom" => h.page_setup.margin_bottom_in_text = val,
        "page.m_left" => h.page_setup.margin_left_in_text = val,
        "page.m_right" => h.page_setup.margin_right_in_text = val,
        "page.gutter" => h.page_setup.gutter_text = val,
        "page.cols_count" => h.page_setup.columns_count_text = val,
        "page.cols_space" => h.page_setup.columns_space_text = val,
        "table.width" => {
            h.table_props.table_width_pt_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.cell_fill" => h.table_props.cell_fill_hex = val,
        "table.col_widths" => h.table_props.column_widths_pt_text = val,
        "table.indent" => {
            h.table_props.table_indent_pt_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.cell_spacing" => {
            h.table_props.cell_spacing_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.def_mar_top" => {
            h.table_props.def_mar_top_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.def_mar_left" => {
            h.table_props.def_mar_left_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.def_mar_bottom" => {
            h.table_props.def_mar_bottom_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.def_mar_right" => {
            h.table_props.def_mar_right_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.row_height" => {
            h.table_props.row_height_text = val;
            h.table_props.row_dirty = true;
        }
        "table.col_width" => {
            h.table_props.col_width_text = val;
            h.table_props.col_dirty = true;
        }
        "table.cell_width" => {
            h.table_props.cell_width_text = val;
            h.table_props.cell_dirty = true;
        }
        "table.cell_mar_top" => {
            h.table_props.cell_mar_top_text = val;
            h.table_props.cell_dirty = true;
        }
        "table.cell_mar_left" => {
            h.table_props.cell_mar_left_text = val;
            h.table_props.cell_dirty = true;
        }
        "table.cell_mar_bottom" => {
            h.table_props.cell_mar_bottom_text = val;
            h.table_props.cell_dirty = true;
        }
        "table.cell_mar_right" => {
            h.table_props.cell_mar_right_text = val;
            h.table_props.cell_dirty = true;
        }
        "table.pos_x" => {
            h.table_props.pos_x_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.pos_y" => {
            h.table_props.pos_y_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.pos_top" => {
            h.table_props.pos_dist_top_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.pos_left" => {
            h.table_props.pos_dist_left_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.pos_bottom" => {
            h.table_props.pos_dist_bottom_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.pos_right" => {
            h.table_props.pos_dist_right_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.alt_title" => {
            h.table_props.alt_title = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.alt_description" => {
            h.table_props.alt_description = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.insert_cols" => h.insert_table.cols_text = val,
        "table.insert_rows" => h.insert_table.rows_text = val,
        "table.insert_width" => {
            h.insert_table.width_pt_text = val;
            h.insert_table_error = None;
        }
        "table.split_cols" => h.split_cell.cols_text = val,
        "table.split_rows" => h.split_cell.rows_text = val,
        "table.formula_expr" => {
            h.table_formula.formula_text = val;
            h.table_formula.validation_error = None;
            h.table_formula.refresh_preview(&view.state.session);
        }
        "table.formula_format" => {
            h.table_formula.number_format = val;
            h.table_formula.validation_error = None;
            h.table_formula.refresh_preview(&view.state.session);
        }
        "table.convert_custom_sep" => {
            h.convert_text_table.custom_char_text = val;
            h.convert_text_table.validation_error = None;
            if !h.convert_text_table.table_to_text {
                h.convert_text_table.sync_auto_columns_and_preview();
                let cols_s = h.convert_text_table.column_count_text.clone();
                view.dialog_host
                    .set_input_text("table.convert_cols", &cols_s, window, cx);
            }
        }
        "table.convert_cols" => {
            h.convert_text_table.column_count_text = val;
            h.convert_text_table.validation_error = None;
            h.convert_text_table.recompute_preview();
        }
        "image.width" => {
            if !h.syncing_image_dimensions
                && let Some(paired_h) = h.image.on_width_text_changed(val)
            {
                view.dialog_host
                    .set_paired_image_dimension("image.height", &paired_h, window, cx);
            }
        }
        "image.height" => {
            if !h.syncing_image_dimensions
                && let Some(paired_w) = h.image.on_height_text_changed(val)
            {
                view.dialog_host
                    .set_paired_image_dimension("image.width", &paired_w, window, cx);
            }
        }
        "image.rot" => h.image.rotation_deg_text = val,
        "image.crop_l" => h.image.crop_left_pct_text = val,
        "image.crop_t" => h.image.crop_top_pct_text = val,
        "image.crop_r" => h.image.crop_right_pct_text = val,
        "image.crop_b" => h.image.crop_bottom_pct_text = val,
        "image.alt" => h.image.alt_text = val,
        "image.title" => h.image.title = val,
        "image.link" => h.image.hyperlink = val,
        "compress.quality" => {
            h.compress_image.jpeg_quality_text = val;
            h.compress_image.validation_error = None;
            refresh_compress_preview = true;
        }
        "compress.custom_ppi" => {
            h.compress_image.custom_ppi_text = val;
            h.compress_image.validation_error = None;
            refresh_compress_preview = true;
        }
        "shape.fill_hex" => {
            h.shape_properties.fill_hex_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.stroke_hex" => {
            h.shape_properties.stroke_hex_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.stroke_width" => {
            h.shape_properties.stroke_width_pt_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.body_text" => {
            h.shape_properties.body_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.margin_l" => {
            h.shape_properties.margin_left_pt_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.margin_t" => {
            h.shape_properties.margin_top_pt_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.margin_r" => {
            h.shape_properties.margin_right_pt_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.margin_b" => {
            h.shape_properties.margin_bottom_pt_text = val;
            h.shape_properties.validation_error = None;
        }
        "smartart.node_label" => apply_smartart_label_edit(view, val, cx),
        "barcode.payload" | "barcode.fg_hex" | "barcode.bg_hex" | "barcode.width"
        | "barcode.height" => apply_barcode_text_edit(view, key, val, cx),
        "media_ole.ole_path" => {
            h.media_ole.ole_path = val;
            h.media_ole.validation_error = None;
        }
        "media_ole.media_path" => {
            h.media_ole.media_path = val;
            h.media_ole.validation_error = None;
        }
        "media_ole.poster_path" => {
            h.media_ole.poster_path = val;
            h.media_ole.validation_error = None;
        }
        "media_ole.online_url" => {
            h.media_ole.online_url = val;
            h.media_ole.validation_error = None;
        }
        "media_ole.label" => {
            h.media_ole.display_label = val;
            h.media_ole.validation_error = None;
        }
        k if k.starts_with("cc.") => {
            apply_content_control_input(&mut h.content_control, k, val);
            h.content_control.validation_error = None;
        }
        "hyperlink.text" => h.hyperlink.text = val,
        "hyperlink.url" => h.hyperlink.url = val,
        "hyperlink.anchor" => h.hyperlink.anchor = val,
        "hyperlink.tip" => h.hyperlink.tooltip = val,
        "bookmark.name" => h.bookmark.name = val,
        "equation.text" => apply_equation_text_edit(view, val, cx),
        "watermark.text" => h.watermark.text = val,
        "watermark.font" => h.watermark.font_family = val,
        "watermark.color" => h.watermark.color_hex = val,
        "watermark.pic_path" => h.watermark.picture_path = val,
        "watermark.pic_scale" => h.watermark.picture_scale_pct = val,
        "dropcap.font" => h.drop_cap.font_family = val,
        "dropcap.lines" => h.drop_cap.lines_text = val,
        "dropcap.chars" => h.drop_cap.char_count_text = val,
        "dropcap.distance" => h.drop_cap.distance_pt_text = val,
        "ln.start" => h.line_numbers.start_at_text = val,
        "ln.count_by" => h.line_numbers.count_by_text = val,
        "ln.distance" => h.line_numbers.from_text_pt_text = val,
        "ml.lvl_text" => {
            h.multilevel_list.lvl_text_input = val;
            h.multilevel_list.flush_active_level_inputs();
        }
        "ml.start" => {
            h.multilevel_list.start_at_text = val;
            h.multilevel_list.flush_active_level_inputs();
        }
        "ml.left" => {
            h.multilevel_list.left_indent_pt_text = val;
            h.multilevel_list.flush_active_level_inputs();
        }
        "ml.hanging" => {
            h.multilevel_list.hanging_indent_pt_text = val;
            h.multilevel_list.flush_active_level_inputs();
        }
        "ml.style_name" => h.multilevel_list.list_style_name = val,
        "cap.custom_label" => {
            h.caption.custom_label = val;
            cx.notify();
        }
        "cap.text" => {
            h.caption.caption_text = val;
            cx.notify();
        }
        "mark_index.main" => {
            h.mark_index_entry.main_entry = val;
            h.mark_index_entry.validation_error = None;
        }
        "mark_index.sub" => {
            h.mark_index_entry.sub_entry = val;
            h.mark_index_entry.validation_error = None;
        }
        "mark_index.cross_ref" => {
            h.mark_index_entry.cross_ref_text = val;
            h.mark_index_entry.validation_error = None;
        }
        "mark_toc.entry" => {
            h.mark_toc_entry.entry_text = val;
            h.mark_toc_entry.validation_error = None;
        }
        "mark_toc.identifier" => {
            h.mark_toc_entry.identifier = val;
            h.mark_toc_entry.validation_error = None;
        }
        "index.columns" => {
            h.insert_index.columns_text = val;
            h.insert_index.validation_error = None;
            h.insert_index.recompute_preview();
        }
        k if k.starts_with("bib.") => {
            formatting_dialogs::apply_manage_sources_input(&mut h.manage_sources, k, val);
            cx.notify();
        }
        "cite.search" => {
            h.insert_citation.search_query = val;
            h.insert_citation.validation_error = None;
            cx.notify();
        }
        "cite.pages" => {
            h.insert_citation.pages = val;
            h.insert_citation.validation_error = None;
            cx.notify();
        }
        "find.query"
        | "find.replace"
        | "find.comment_author"
        | "find.fmt_font"
        | "find.fmt_size"
        | "find.fmt_color"
        | "find.rep_font"
        | "find.rep_size"
        | "find.rep_color" => apply_find_text_edit(&mut h.find_replace, key, val),
        "style.new_name" => h.new_style.name = val,
        "style.new_id" => h.new_style.style_id = val,
        "style.new_font" => h.new_style.font_family = val,
        "style.new_size" => h.new_style.font_size_pt = val,
        "style.new_color" => h.new_style.color_hex = val,
        "style.new_before" => h.new_style.space_before_pt = val,
        "style.new_after" => h.new_style.space_after_pt = val,
        k if k.starts_with("style_fmt.") => {
            style_format_editors::apply_style_fmt_input(h, k, val, cx);
        }
        "style.new_parent_search" => {
            h.new_style.parent_search_query = val;
            cx.notify();
        }
        "style.new_next_search" => {
            h.new_style.next_style_search_query = val;
            cx.notify();
        }
        "style.mod_name" => h.modify_style.name = val,
        "style.mod_font" => h.modify_style.font_family = val,
        "style.mod_size" => h.modify_style.font_size_pt = val,
        "style.mod_color" => h.modify_style.color_hex = val,
        "style.mod_before" => h.modify_style.space_before_pt = val,
        "style.mod_after" => h.modify_style.space_after_pt = val,
        "style.mod_search" => {
            h.modify_style.style_search_query = val;
            cx.notify();
        }
        "style.mod_base_search" => {
            h.modify_style.based_on_search_query = val;
            cx.notify();
        }
        "style.mod_next_search" => {
            h.modify_style.next_style_search_query = val;
            cx.notify();
        }
        "style.rename" => h.manage_styles.rename_text = val,
        "tstyle.fill" => h.table_style.cell_fill_hex = val,
        "tstyle.tbl_fill" => h.table_style.tbl_fill_hex = val,
        "tstyle.border_color" => h.table_style.border_color_hex = val,
        "tstyle.text_color" => h.table_style.text_color_hex = val,
        "tstyle.row_band" => h.table_style.row_band_size_text = val,
        "tstyle.col_band" => h.table_style.col_band_size_text = val,
        "tstyle.new_name" => h.table_style.new_style_name = val,
        "proof.replacement" => h.spelling.replacement_text = val,
        "compliance.replacement" => {
            h.compliance_correct.replacement_text = val;
            h.compliance_correct.error_message = None;
        }
        "thesaurus.query" => {
            h.thesaurus.query_text = val;
            h.thesaurus.validation_error = None;
        }
        "hyph.zone" | "hyph.consecutive" | "hyph.min_word" | "hyph.min_leading"
        | "hyph.min_trailing" | "hyph.ws_min" | "hyph.ws_desired" | "hyph.ws_max" => {
            apply_hyphenation_text_edit(&mut h.hyphenation, key, val);
            cx.notify();
        }
        "lang.primary" => {
            h.language.lang = val;
            if h.language.pending_template_switch.take().is_some() {
                cx.notify();
            }
        }
        "lang.east_asia" => h.language.east_asia = val,
        "lang.bidi" => h.language.bidi = val,
        "print.range" => {
            let cat = catalog(view.state.session.locale());
            if apply_print_text_edit(&mut h.print, key, val, cat) {
                view.refresh_print_dialog_preview(window, cx);
            }
        }
        "print.copies" => {
            let cat = catalog(view.state.session.locale());
            let _ = apply_print_text_edit(&mut h.print, key, val, cat);
            cx.notify();
        }
        "compare.orig" | "compare.rev" | "compare.author" => {
            apply_compare_text_edit(&mut h.compare, key, val);
            cx.notify();
        }
        "merge.base"
        | "merge.ours"
        | "merge.theirs"
        | "merge.ours_author"
        | "merge.theirs_author" => {
            apply_merge_text_edit(&mut h.merge, key, val);
            cx.notify();
        }
        "redact.search" => {
            h.redaction.search_term = val;
            h.redaction.validation_error = None;
            h.redaction.status_message = None;
        }
        "redact.rect_page" => {
            h.redaction.rect_page = val;
            h.redaction.validation_error = None;
            h.redaction.status_message = None;
        }
        "redact.rect_x" => {
            h.redaction.rect_x_pt = val;
            h.redaction.validation_error = None;
            h.redaction.status_message = None;
        }
        "redact.rect_y" => {
            h.redaction.rect_y_pt = val;
            h.redaction.validation_error = None;
            h.redaction.status_message = None;
        }
        "redact.rect_w" => {
            h.redaction.rect_width_pt = val;
            h.redaction.validation_error = None;
            h.redaction.status_message = None;
        }
        "redact.rect_h" => {
            h.redaction.rect_height_pt = val;
            h.redaction.validation_error = None;
            h.redaction.status_message = None;
        }
        "version.save_label" => {
            h.save_named_version.label = val;
            h.save_named_version.validation_error = None;
        }
        "settings.ui_scale" => {
            h.settings.ui_scale_pct_text = val;
            h.settings.validation_error = None;
            cx.notify();
        }
        "settings.grid_spacing" => {
            h.settings.grid_spacing_pt_text = val;
            h.settings.validation_error = None;
        }
        "settings.baseline_step" => {
            h.settings.baseline_step_pt_text = val;
            h.settings.validation_error = None;
        }
        "settings.author" => h.settings.reviewer_author = val,
        "settings.dict_word" => {
            h.settings.new_dict_word = val;
            h.settings.validation_error = None;
        }
        "settings.keyboard_search" => {
            h.settings.keyboard_search_query = val;
            h.settings.ensure_valid_keyboard_selection(
                crate::keymap_bridge::current_key_platform(),
                catalog(locale),
            );
            h.settings.validation_error = None;
            cx.notify();
        }
        "settings.lt_endpoint" => {
            h.settings.languagetool_endpoint = val;
            h.settings.languagetool_test_status = None;
            h.settings.validation_error = None;
        }
        "settings.lt_timeout" => {
            h.settings.languagetool_timeout_ms_text = val;
            h.settings.languagetool_test_status = None;
            h.settings.validation_error = None;
        }
        "sym.search" => {
            h.insert_symbol.search_query = val;
            if let Some(first) = h.insert_symbol.filtered_entries().first() {
                h.insert_symbol.selected_glyph = first.glyph.to_owned();
            }
            h.insert_symbol.validation_error = None;
            cx.notify();
        }
        "goto.value" => {
            h.go_to_last_values.insert(h.go_to.target_kind, val.clone());
            h.go_to.input_text = val;
            h.go_to.validation_error = None;
        }
        "docprops.title" => {
            h.document_properties.title = val;
            h.document_properties.validation_error = None;
        }
        "docprops.subject" => {
            h.document_properties.subject = val;
            h.document_properties.validation_error = None;
        }
        "docprops.author" => {
            h.document_properties.author = val;
            h.document_properties.validation_error = None;
        }
        "docprops.category" => {
            h.document_properties.category = val;
            h.document_properties.validation_error = None;
        }
        "docprops.keywords" => {
            h.document_properties.keywords = val;
            h.document_properties.validation_error = None;
        }
        "docprops.description" => {
            h.document_properties.description = val;
            h.document_properties.validation_error = None;
        }
        "docprops.first_page_number" => {
            h.document_properties.first_page_number_text = val;
            h.document_properties.validation_error = None;
        }
        "docprops.custom_name" => {
            h.document_properties.custom_new_name = val;
            h.document_properties.validation_error = None;
        }
        "docprops.custom_value" => {
            h.document_properties.custom_new_value = val;
            h.document_properties.validation_error = None;
        }
        "batch_export.dir" => {
            h.batch_export.output_dir = val;
            h.batch_export.validation_error = None;
        }
        "font_viewer.sample" => {
            h.font_viewer.sample_text = val;
            cx.notify();
        }
        "mail_merge.output_path" => {
            h.mail_merge.output_path = val;
            h.mail_merge.error_message = None;
            cx.notify();
        }
        "master_template.path" => {
            h.master_apply_template.template_path = val;
            h.master_apply_template.validation_error = None;
            h.master_apply_template.status_summary = None;
            cx.notify();
        }
        k if k.starts_with("convert_master.") => {
            let _ = convert_master_dialog::apply_convert_master_text_edit(
                &mut h.convert_master,
                k,
                val,
            );
        }
        "edition.field.0" => h.edition_action.set_text_slot(0, val),
        "edition.field.1" => h.edition_action.set_text_slot(1, val),
        "edition.field.2" => h.edition_action.set_text_slot(2, val),
        "edition.field.3" => h.edition_action.set_text_slot(3, val),
        "edition.field.4" => h.edition_action.set_text_slot(4, val),
        "edition.field.5" => h.edition_action.set_text_slot(5, val),
        "edition.field.6" => h.edition_action.set_text_slot(6, val),
        "edition.field.7" => h.edition_action.set_text_slot(7, val),
        "about.license_paste" => {
            h.about.license_paste_text = val;
            h.about.error_message = None;
        }
        _ => {}
    }
    if refresh_font_caps {
        view.dialog_host
            .font
            .refresh_capabilities(&mut view.state.session);
    }
    if refresh_compress_preview {
        view.dialog_host
            .compress_image
            .refresh_preview(&view.state.session);
    }
    if key_triggers_live_preview(key) {
        cx.notify();
    }
}

fn apply_hyphenation_text_edit(
    h: &mut proofing_templates::HyphenationDialogState,
    key: &str,
    val: String,
) {
    match key {
        "hyph.zone" => h.zone_pt_text = val,
        "hyph.consecutive" => h.consecutive_limit_text = val,
        "hyph.min_word" => h.min_word_length_text = val,
        "hyph.min_leading" => h.min_leading_chars_text = val,
        "hyph.min_trailing" => h.min_trailing_chars_text = val,
        "hyph.ws_min" => h.word_spacing_min_text = val,
        "hyph.ws_desired" => h.word_spacing_desired_text = val,
        "hyph.ws_max" => h.word_spacing_max_text = val,
        _ => {}
    }
    h.validation_error = None;
}

fn key_triggers_live_preview(key: &str) -> bool {
    key.starts_with("font.")
        || key.starts_with("para.")
        || key.starts_with("borders.")
        || key.starts_with("page.")
        || key.starts_with("dropcap.")
        || key.starts_with("ln.")
        || key.starts_with("table.formula_")
        || key.starts_with("table.convert_")
        || key.starts_with("style.new_")
        || key.starts_with("style.mod_")
        || key.starts_with("find.fmt_")
        || key.starts_with("find.rep_")
        || key.starts_with("compress.")
        || key.starts_with("cc.")
        || key == "index.columns"
        || key.starts_with("convert_master.")
}

pub(crate) fn prepare_paste_special_state_on_open(
    host: &mut DialogHost,
    settings: &crate::profile::DesktopSettings,
) {
    host.paste_special = formatting_dialogs::PasteSpecialDialogState::from_saved(
        settings.default_paste_mode,
        settings.last_paste_special_mode,
        settings.has_custom_default_paste_mode,
    );
}

pub(crate) fn prepare_find_replace_state_on_open(
    host: &mut DialogHost,
    replace: bool,
    session: &EditorSession,
) {
    let target = ActiveDialog::FindReplace { replace };
    if host.pending_preserve_dialog.take() == Some(target) {
        host.find_replace.replace_mode = replace;
        return;
    }
    host.find_replace.prepare_for_dialog_open(replace, session);
}

fn prepare_find_replace_dialog(
    ws: &mut AppWorkspaceView,
    replace: bool,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    let cat = catalog(ws.state.session.locale());
    prepare_find_replace_state_on_open(&mut ws.dialog_host, replace, &ws.state.session);
    let fr = &ws.dialog_host.find_replace;
    let fq = fr.find_text.clone();
    let rq = fr.replace_text.clone();
    let author = fr.comment_author.clone();
    let fmt_font = fr.find_font_family_text.clone();
    let fmt_size = fr.find_font_size_text.clone();
    let rep_font = fr.replace_font_family_text.clone();
    let rep_size = fr.replace_font_size_text.clone();

    let author_ph = cat.translate("findReplace.commentAuthorPlaceholder");
    sync_input_pair(ws, "find.query", &fq, "", window, cx);
    sync_input_pair(ws, "find.replace", &rq, "", window, cx);
    sync_input_pair(ws, "find.comment_author", &author, &author_ph, window, cx);
    sync_input_pair(ws, "find.fmt_font", &fmt_font, "", window, cx);
    sync_input_pair(ws, "find.fmt_size", &fmt_size, "11 pt", window, cx);
    sync_input_pair(ws, "find.rep_font", &rep_font, "", window, cx);
    sync_input_pair(ws, "find.rep_size", &rep_size, "11 pt", window, cx);
    Some("find.query")
}

fn apply_find_text_edit(fr: &mut find_replace::FindReplaceDialogState, key: &str, val: String) {
    match key {
        "find.query" => {
            fr.find_text = val;
            fr.invalidate_matches();
        }
        "find.replace" => fr.replace_text = val,
        "find.comment_author" => {
            fr.comment_author = val;
            fr.invalidate_matches();
        }
        "find.fmt_font" => fr.set_find_font_family_text(val),
        "find.fmt_size" => fr.set_find_font_size_text(val),
        "find.fmt_color" => fr.set_find_color_text(val),
        "find.rep_font" => fr.set_replace_font_family_text(val),
        "find.rep_size" => fr.set_replace_font_size_text(val),
        "find.rep_color" => fr.set_replace_color_text(val),
        _ => {}
    }
}

pub(crate) fn apply_compare_text_edit(
    compare: &mut compare_dialog::CompareDialogState,
    key: &str,
    val: String,
) {
    match key {
        "compare.orig" => compare.original_path = val,
        "compare.rev" => compare.revised_path = val,
        "compare.author" => compare.author = val,
        _ => return,
    }
    compare.validation_error = None;
    compare.status_message = None;
}

pub(crate) fn apply_merge_text_edit(
    merge: &mut compare_dialog::MergeDialogState,
    key: &str,
    val: String,
) {
    match key {
        "merge.base" => merge.base_path = val,
        "merge.ours" => merge.ours_path = val,
        "merge.theirs" => merge.theirs_path = val,
        "merge.ours_author" => merge.ours_author = val,
        "merge.theirs_author" => merge.theirs_author = val,
        _ => return,
    }
    merge.validation_error = None;
    merge.status_message = None;
}

pub(crate) fn apply_print_text_edit(
    print: &mut print_dialog::PrintDialogState,
    key: &str,
    val: String,
    cat: &Catalog,
) -> bool {
    match key {
        "print.range" => {
            print.range_all = false;
            print.page_range_text = val;
            true
        }
        "print.copies" => {
            print.copies_text = val;
            print.validate_copies_input(cat);
            false
        }
        _ => false,
    }
}

/// Returns the localized modal title for `dialog` using `cat`.
#[must_use]
pub fn dialog_title_for_kind(dialog: &ActiveDialog, cat: &Catalog) -> String {
    match dialog {
        ActiveDialog::Font => cat.translate("desktop.formatFont"),
        ActiveDialog::Paragraph => cat.translate("dialogs.paragraph.title"),
        ActiveDialog::Tabs => cat.translate("dialogs.tabs.title"),
        ActiveDialog::BordersAndShading => cat.translate("desktop.formatBordersAndShading"),
        ActiveDialog::PageBorders => cat.translate("dialogs.pageBorders.title"),
        ActiveDialog::PageSetup => cat.translate("dialogs.pageSetup.title"),
        ActiveDialog::TableProperties => cat.translate("tableAdvanced.tableProperties"),
        ActiveDialog::SplitCell => cat.translate("dialogs.splitCell.title"),
        ActiveDialog::TableFormula => cat.translate("dialogs.tableFormula.title"),
        ActiveDialog::TableSort => cat.translate("dialogs.tableSort.title"),
        ActiveDialog::ConvertTextTable {
            table_to_text: false,
        } => cat.translate("dialogs.convertTextTable.convertTextTitle"),
        ActiveDialog::ConvertTextTable {
            table_to_text: true,
        } => cat.translate("dialogs.convertTextTable.convertTableTitle"),
        ActiveDialog::ImageCrop => cat.translate("dialogs.imageProperties.cropTitle"),
        ActiveDialog::ImageProperties => cat.translate("dialogs.imageProperties.title"),
        ActiveDialog::ImageResize => cat.translate("dialogs.imageProperties.sizeTitle"),
        ActiveDialog::ShapeResize => cat.translate("dialogs.shapeResize.title"),
        ActiveDialog::CompressImage => cat.translate("dialogs.compressImage.title"),
        ActiveDialog::InsertShape => cat.translate("dialogs.insertShape.title"),
        ActiveDialog::ShapeProperties => cat.translate("dialogs.shapeProperties.title"),
        ActiveDialog::SmartArt => cat.translate("dialogs.smartArt.title"),
        ActiveDialog::InsertBarcode => cat.translate("dialogs.barcode.title"),
        ActiveDialog::InsertMediaOle => cat.translate("dialogs.mediaOle.title"),
        ActiveDialog::ContentControl => cat.translate("dialogs.contentControl.title"),
        ActiveDialog::Hyperlink => cat.translate("dialogs.hyperlink.title"),
        ActiveDialog::Bookmark => cat.translate("dialogs.bookmark.title"),
        ActiveDialog::Equation => cat.translate("dialogs.equation.title"),
        ActiveDialog::Watermark => cat.translate("dialogs.watermark.title"),
        ActiveDialog::DropCap => cat.translate("dropCap.title"),
        ActiveDialog::LineNumbers => cat.translate("dialogs.lineNumbers.title"),
        ActiveDialog::MultilevelList => cat.translate("dialogs.multilevelList.title"),
        ActiveDialog::Caption => cat.translate("dialogs.caption.title"),
        ActiveDialog::TableOfFigures => cat.translate("dialogs.tableOfFigures.title"),
        ActiveDialog::CrossReference => cat.translate("dialogs.crossReference.title"),
        ActiveDialog::MarkIndexEntry => cat.translate("dialogs.markIndexEntry.title"),
        ActiveDialog::MarkTocEntry => cat.translate("dialogs.markTocEntry.title"),
        ActiveDialog::InsertIndex => cat.translate("dialogs.insertIndex.title"),
        ActiveDialog::ManageSources => cat.translate("dialogs.manageSources.title"),
        ActiveDialog::InsertCitation => cat.translate("dialogs.insertCitation.title"),
        ActiveDialog::MasterDocument => cat.translate("dialogs.masterDocument.title"),
        ActiveDialog::MasterApplyTemplate => cat.translate("dialogs.masterTemplate.title"),
        ActiveDialog::ConvertToMasterPrompt => cat.translate("dialogs.convertMasterPrompt.title"),
        ActiveDialog::ConvertToMasterDocument => cat.translate("dialogs.convertMaster.title"),
        ActiveDialog::MultiOpenPrompt => cat.translate("dialogs.multiOpenPrompt.title"),
        ActiveDialog::FindReplace { .. } => cat.translate("findReplace.title"),
        ActiveDialog::WordCount => cat.translate("desktop.wordCountTitle"),
        ActiveDialog::NewStyle => cat.translate("stylesDialog.newStyleTitle"),
        ActiveDialog::ModifyStyle => cat.translate("stylesDialog.modifyStyleTitle"),
        ActiveDialog::ManageStyles => cat.translate("stylesDialog.manageTitle"),
        ActiveDialog::TableStyle => cat.translate("stylesDialog.tableStyleTitle"),
        ActiveDialog::Spelling => cat.translate("proofing.spellingTitle"),
        ActiveDialog::Compliance => cat.translate("compliance.dialogTitle"),
        ActiveDialog::ComplianceCorrect => cat.translate("compliance.correctDialog.title"),
        ActiveDialog::LanguagesOverview => cat.translate("languagesOverview.title"),
        ActiveDialog::Thesaurus => cat.translate("dialogs.thesaurus.title"),
        ActiveDialog::Hyphenation => cat.translate("dialogs.hyphenation.title"),
        ActiveDialog::Language => cat.translate("proofing.titleLanguage"),
        ActiveDialog::Print => cat.translate("print.title"),
        ActiveDialog::About => cat.translate("about.title"),
        ActiveDialog::RecoveryPrompt => cat.translate("recovery.restoreTitle"),
        ActiveDialog::UnsavedChangesPrompt => cat.translate("savePrompt.title"),
        ActiveDialog::CompareDocuments => cat.translate("compare.title"),
        ActiveDialog::MergeDocuments => cat.translate("dialogs.merge.title"),
        ActiveDialog::PrivacyInspector => cat.translate("dialogs.privacy.title"),
        ActiveDialog::Redaction => cat.translate("dialogs.redaction.title"),
        ActiveDialog::SaveNamedVersion => cat.translate("versionHistory.saveNamed"),
        ActiveDialog::MarkdownSaveLossPrompt => cat.translate("markdownSave.title"),
        ActiveDialog::OdtSaveLossPrompt => cat.translate("odtSave.title"),
        ActiveDialog::ExportLossPrompt => cat.translate("exportLoss.title"),
        ActiveDialog::PasteSpecial => cat.translate("pasteSpecial.title"),
        ActiveDialog::ProtectDocument => cat.translate("protectDocument.title"),
        ActiveDialog::Settings => cat.translate("dialogs.settings.dialogTitle"),
        ActiveDialog::OnboardingWizard => cat.translate("onboarding.title"),
        ActiveDialog::InsertSymbol => cat.translate("dialogs.insertSymbol.dialogTitle"),
        ActiveDialog::GoTo => cat.translate("dialogs.goTo.dialogTitle"),
        ActiveDialog::DocumentProperties => cat.translate("dialogs.docProps.dialogTitle"),
        ActiveDialog::BatchExport => cat.translate("dialogs.batchExport.title"),
        ActiveDialog::ImportNotices => cat.translate("dialogs.importNotices.title"),
        ActiveDialog::FontViewer => cat.translate("fontViewer.title"),
        ActiveDialog::MailMerge => cat.translate("dialogs.mailMerge.title"),
        ActiveDialog::InsertTable => cat.translate("dialogs.insertTable.dialogTitle"),
        ActiveDialog::ColorPicker => cat.translate("colorPicker.dialogTitle"),
        ActiveDialog::UpdateCheck => cat.translate("update.title"),
        ActiveDialog::EditionAction => "Edition Action".to_owned(),
        ActiveDialog::None => String::new(),
    }
}

const fn dialog_width_for_kind(dialog: &ActiveDialog) -> f32 {
    match dialog {
        ActiveDialog::Settings => 960.0,
        ActiveDialog::ManageSources => 920.0,
        ActiveDialog::ConvertToMasterDocument => {
            convert_master_dialog::CONVERT_MASTER_DIALOG_WIDTH_PX
        }
        ActiveDialog::Print => 860.0,
        ActiveDialog::FindReplace { .. } => 840.0,
        ActiveDialog::TableProperties | ActiveDialog::Paragraph | ActiveDialog::Tabs => 800.0,
        ActiveDialog::Equation => 780.0,
        ActiveDialog::OnboardingWizard => 800.0,
        ActiveDialog::DocumentProperties | ActiveDialog::Redaction => 740.0,
        ActiveDialog::SmartArt | ActiveDialog::InsertBarcode => 720.0,
        ActiveDialog::PageSetup => 710.0,
        ActiveDialog::Hyphenation => 700.0,
        ActiveDialog::InsertShape
        | ActiveDialog::Thesaurus
        | ActiveDialog::ImageProperties
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize
        | ActiveDialog::ImageCrop => 680.0,
        ActiveDialog::MultilevelList
        | ActiveDialog::MasterDocument
        | ActiveDialog::ContentControl
        | ActiveDialog::InsertMediaOle => 660.0,
        ActiveDialog::ModifyStyle => style_dialogs::MODIFY_STYLE_DIALOG_WIDTH_PX,
        ActiveDialog::NewStyle => style_dialogs::NEW_STYLE_DIALOG_WIDTH_PX,
        ActiveDialog::ShapeProperties
        | ActiveDialog::MergeDocuments
        | ActiveDialog::PageBorders
        | ActiveDialog::BordersAndShading
        | ActiveDialog::Font
        | ActiveDialog::ManageStyles
        | ActiveDialog::CompressImage
        | ActiveDialog::CompareDocuments
        | ActiveDialog::PrivacyInspector => 640.0,
        ActiveDialog::DropCap
        | ActiveDialog::LineNumbers
        | ActiveDialog::MarkTocEntry
        | ActiveDialog::InsertTable => 630.0,
        ActiveDialog::InsertSymbol
        | ActiveDialog::BatchExport
        | ActiveDialog::CrossReference
        | ActiveDialog::MarkIndexEntry
        | ActiveDialog::InsertIndex
        | ActiveDialog::InsertCitation
        | ActiveDialog::TableSort
        | ActiveDialog::GoTo => 580.0,
        ActiveDialog::WordCount
        | ActiveDialog::SplitCell
        | ActiveDialog::PasteSpecial
        | ActiveDialog::UnsavedChangesPrompt => 520.0,
        ActiveDialog::About => 560.0,
        ActiveDialog::UpdateCheck => 540.0,
        ActiveDialog::ColorPicker => color_picker::COLOR_PICKER_DIALOG_WIDTH_PX,
        ActiveDialog::FontViewer => font_viewer::FONT_VIEWER_DIALOG_WIDTH_PX,
        ActiveDialog::MailMerge => mail_merge_dialog::MAIL_MERGE_DIALOG_WIDTH_PX,
        ActiveDialog::Compliance => compliance_dialog::COMPLIANCE_DIALOG_WIDTH_PX,
        ActiveDialog::ComplianceCorrect => compliance_dialog::COMPLIANCE_CORRECT_DIALOG_WIDTH_PX,
        ActiveDialog::LanguagesOverview => {
            languages_overview_dialog::LANGUAGES_OVERVIEW_DIALOG_WIDTH_PX
        }
        ActiveDialog::EditionAction => edition_action_dialog::EDITION_ACTION_DIALOG_WIDTH_PX,
        ActiveDialog::ImportNotices => 640.0,
        ActiveDialog::Language => 660.0,
        ActiveDialog::ConvertTextTable { .. } => 500.0,
        ActiveDialog::ConvertToMasterPrompt => {
            convert_master_dialog::CONVERT_MASTER_PROMPT_WIDTH_PX
        }
        ActiveDialog::MasterApplyTemplate => {
            master_template_dialog::MASTER_APPLY_TEMPLATE_WIDTH_PX
        }
        ActiveDialog::MultiOpenPrompt => multi_open_dialog::MULTI_OPEN_PROMPT_WIDTH_PX,
        _ => 600.0,
    }
}

pub(super) const fn tabbed_dialog_panel_height_px(dialog: ActiveDialog) -> Option<f32> {
    match dialog {
        ActiveDialog::Settings | ActiveDialog::Paragraph | ActiveDialog::Tabs => Some(590.0),
        ActiveDialog::TableProperties => Some(510.0),
        ActiveDialog::FindReplace { .. } => Some(430.0),
        ActiveDialog::Font => Some(420.0),
        ActiveDialog::InsertBarcode => Some(440.0),
        ActiveDialog::ImageProperties | ActiveDialog::ImageCrop | ActiveDialog::ImageResize => {
            Some(260.0)
        }
        ActiveDialog::ShapeResize => Some(220.0),
        ActiveDialog::InsertSymbol => Some(310.0),
        ActiveDialog::InsertMediaOle => Some(360.0),
        ActiveDialog::Watermark => Some(220.0),
        ActiveDialog::GoTo => Some(240.0),
        _ => None,
    }
}

pub(super) const fn tabbed_dialog_chrome_height_px(dialog: ActiveDialog) -> f32 {
    match dialog {
        ActiveDialog::Font => 290.0,
        ActiveDialog::InsertMediaOle => 220.0,
        ActiveDialog::FindReplace { .. } => 190.0,
        ActiveDialog::Settings
        | ActiveDialog::Paragraph
        | ActiveDialog::Tabs
        | ActiveDialog::TableProperties
        | ActiveDialog::ShapeResize => 130.0,
        _ => 150.0,
    }
}

/// Wraps a dialog form body in a bounded vertical scroll container with focus-halo padding and
/// reserved right scrollbar gutter so pinned banners stay visible and controls never clip.
pub(super) fn scrollable_dialog_body(
    id: impl Into<gpui_kit::ElementId>,
    children: Vec<AnyElement>,
) -> AnyElement {
    v_flex()
        .id(id)
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .overflow_y_scrollbar()
        .pl(px(3.0))
        .pt(px(2.0))
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .pb_2()
        .gap_2()
        .children(children)
        .into_any_element()
}

pub(super) fn scrollable_tab_panel(
    id: impl Into<gpui_kit::ElementId>,
    children: Vec<AnyElement>,
) -> AnyElement {
    scrollable_dialog_body(id, children)
}

fn build_dialog_content_and_footer(
    ws: &AppWorkspaceView,
    dialog: ActiveDialog,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    match dialog {
        ActiveDialog::Font => formatting_dialogs::build_font_dialog(ws, weak, cat, cx),
        ActiveDialog::Paragraph | ActiveDialog::Tabs => {
            formatting_dialogs::build_paragraph_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::BordersAndShading => {
            formatting_dialogs::build_borders_shading_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::PageBorders => {
            formatting_dialogs::build_page_borders_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::PageSetup => formatting_dialogs::build_page_setup_dialog(ws, weak, cat, cx),
        ActiveDialog::TableProperties => {
            formatting_dialogs::build_table_properties_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::SplitCell => formatting_dialogs::build_split_cell_dialog(ws, weak, cat, cx),
        ActiveDialog::TableFormula => {
            formatting_dialogs::build_table_formula_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::TableSort => formatting_dialogs::build_table_sort_dialog(ws, weak, cat, cx),
        ActiveDialog::ConvertTextTable { .. } => {
            formatting_dialogs::build_convert_text_table_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize => formatting_dialogs::build_image_dialog(ws, weak, cat, cx),
        ActiveDialog::CompressImage => {
            formatting_dialogs::build_compress_image_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::InsertShape => {
            formatting_dialogs::build_insert_shape_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ShapeProperties => {
            formatting_dialogs::build_shape_properties_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::SmartArt => formatting_dialogs::build_smartart_dialog(ws, weak, cat, cx),
        ActiveDialog::InsertBarcode => formatting_dialogs::build_barcode_dialog(ws, weak, cat, cx),
        ActiveDialog::InsertMediaOle => {
            formatting_dialogs::build_media_ole_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ContentControl => {
            formatting_dialogs::build_content_control_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::Hyperlink => formatting_dialogs::build_hyperlink_dialog(ws, weak, cat, cx),
        ActiveDialog::Bookmark => formatting_dialogs::build_bookmark_dialog(ws, weak, cat, cx),
        ActiveDialog::Equation => formatting_dialogs::build_equation_dialog(ws, weak, cat, cx),
        ActiveDialog::Watermark => formatting_dialogs::build_watermark_dialog(ws, weak, cat, cx),
        ActiveDialog::DropCap => formatting_dialogs::build_drop_cap_dialog(ws, weak, cat, cx),
        ActiveDialog::LineNumbers => {
            formatting_dialogs::build_line_numbers_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MultilevelList => {
            formatting_dialogs::build_multilevel_list_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::Caption => formatting_dialogs::build_caption_dialog(ws, weak, cat, cx),
        ActiveDialog::TableOfFigures => {
            formatting_dialogs::build_table_of_figures_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::CrossReference => {
            formatting_dialogs::build_cross_reference_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MarkIndexEntry => {
            formatting_dialogs::build_mark_index_entry_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MarkTocEntry => {
            formatting_dialogs::build_mark_toc_entry_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::InsertIndex => {
            formatting_dialogs::build_insert_index_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ManageSources => {
            formatting_dialogs::build_manage_sources_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::InsertCitation => {
            formatting_dialogs::build_insert_citation_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MasterDocument => {
            formatting_dialogs::build_master_document_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MasterApplyTemplate => {
            master_template_dialog::build_master_apply_template_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ConvertToMasterPrompt => {
            convert_master_dialog::build_convert_master_prompt_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ConvertToMasterDocument => {
            convert_master_dialog::build_convert_master_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MultiOpenPrompt => {
            multi_open_dialog::build_multi_open_prompt_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::PasteSpecial => {
            formatting_dialogs::build_paste_special_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::FindReplace { .. } => {
            find_replace::build_find_replace_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::WordCount => find_replace::build_word_count_dialog(ws, weak, cat, cx),
        ActiveDialog::NewStyle => style_dialogs::build_new_style_dialog(ws, weak, cat, cx),
        ActiveDialog::ModifyStyle => style_dialogs::build_modify_style_dialog(ws, weak, cat, cx),
        ActiveDialog::ManageStyles => style_dialogs::build_manage_styles_dialog(ws, weak, cat, cx),
        ActiveDialog::TableStyle => style_dialogs::build_table_style_dialog(ws, weak, cat, cx),
        ActiveDialog::Spelling => proofing_templates::build_spelling_dialog(ws, weak, cat, cx),
        ActiveDialog::Compliance => compliance_dialog::build_compliance_dialog(ws, weak, cat, cx),
        ActiveDialog::ComplianceCorrect => {
            compliance_dialog::build_compliance_correct_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::LanguagesOverview => {
            languages_overview_dialog::build_languages_overview_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::Thesaurus => proofing_templates::build_thesaurus_dialog(ws, weak, cat, cx),
        ActiveDialog::Hyphenation => {
            proofing_templates::build_hyphenation_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::Language => proofing_templates::build_language_dialog(ws, weak, cat, cx),
        ActiveDialog::Print => print_dialog::build_print_dialog(ws, weak, cat, cx),
        ActiveDialog::RecoveryPrompt => {
            proofing_templates::build_recovery_prompt_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::About => proofing_templates::build_about_dialog(ws, weak, cat, cx),
        ActiveDialog::CompareDocuments => {
            compare_dialog::build_compare_documents_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MergeDocuments => compare_dialog::build_merge_dialog(ws, weak, cat, cx),
        ActiveDialog::PrivacyInspector => {
            privacy_dialogs::build_privacy_inspector_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::Redaction => privacy_dialogs::build_redaction_dialog(ws, weak, cat, cx),
        ActiveDialog::SaveNamedVersion => {
            compare_dialog::build_save_named_version_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::MarkdownSaveLossPrompt => {
            proofing_templates::build_markdown_save_loss_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::OdtSaveLossPrompt => {
            proofing_templates::build_odt_save_loss_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ExportLossPrompt => {
            proofing_templates::build_export_loss_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ProtectDocument => {
            protect_dialog::build_protect_document_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::Settings => shell_dialogs::build_settings_dialog(ws, weak, cat, cx),
        ActiveDialog::OnboardingWizard => {
            onboarding_dialog::build_onboarding_wizard_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::InsertSymbol => shell_dialogs::build_insert_symbol_dialog(ws, weak, cat, cx),
        ActiveDialog::GoTo => shell_dialogs::build_go_to_dialog(ws, weak, cat, cx),
        ActiveDialog::DocumentProperties => {
            shell_dialogs::build_document_properties_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::BatchExport => shell_dialogs::build_batch_export_dialog(ws, weak, cat, cx),
        ActiveDialog::ImportNotices => {
            shell_dialogs::build_import_notices_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::FontViewer => font_viewer::build_font_viewer_dialog(ws, weak, cat, cx),
        ActiveDialog::MailMerge => mail_merge_dialog::build_mail_merge_dialog(ws, weak, cat, cx),
        ActiveDialog::InsertTable => {
            formatting_dialogs::build_insert_table_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::ColorPicker => color_picker::build_color_picker_dialog(ws, weak, cat, cx),
        ActiveDialog::UnsavedChangesPrompt => {
            proofing_templates::build_unsaved_changes_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::EditionAction => {
            edition_action_dialog::build_edition_action_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::UpdateCheck => {
            update_dialog::build_update_check_dialog(ws, weak, cat, cx)
        }
        ActiveDialog::None => (Vec::new(), div().into_any_element()),
    }
}

fn cancel_pending_prompt_state_for_dialog(
    ws: &mut AppWorkspaceView,
    closed_dialog: ActiveDialog,
    cx: &mut Context<AppWorkspaceView>,
) {
    if proofing_templates::should_cancel_unsaved_on_close(closed_dialog)
        && ws.state.chrome.active_dialog == ActiveDialog::UnsavedChangesPrompt
    {
        ws.state.cancel_pending_lifecycle_action();
    }
    if closed_dialog == ActiveDialog::RecoveryPrompt
        && ws.state.chrome.active_dialog == ActiveDialog::RecoveryPrompt
    {
        ws.dismiss_recovery_prompt(cx);
    }
    if closed_dialog == ActiveDialog::MarkdownSaveLossPrompt
        && ws.state.chrome.active_dialog == ActiveDialog::MarkdownSaveLossPrompt
    {
        ws.state.cancel_pending_markdown_save();
        ws.state.pending_lifecycle_action = None;
    }
    if closed_dialog == ActiveDialog::OdtSaveLossPrompt
        && ws.state.chrome.active_dialog == ActiveDialog::OdtSaveLossPrompt
    {
        ws.state.cancel_pending_odt_save();
        ws.state.pending_lifecycle_action = None;
    }
    if closed_dialog == ActiveDialog::LanguagesOverview
        && ws.state.chrome.active_dialog == ActiveDialog::LanguagesOverview
        && ws.state.pending_language_save.is_some()
    {
        ws.state.cancel_pending_language_save();
        ws.state.pending_lifecycle_action = None;
    }
    if closed_dialog == ActiveDialog::ExportLossPrompt
        && ws.state.chrome.active_dialog == ActiveDialog::ExportLossPrompt
    {
        ws.state.cancel_pending_export_loss();
    }
    if closed_dialog == ActiveDialog::MergeDocuments {
        ws.dialog_host.merge_browse_target = None;
    }
    if closed_dialog == ActiveDialog::Language {
        ws.dialog_host.language.pending_template_switch = None;
    }
    if closed_dialog == ActiveDialog::MasterApplyTemplate {
        ws.dialog_host.pending_return_to_master_dialog = false;
        ws.dialog_host.master_apply_template.return_to_master_dialog = false;
    }
    if closed_dialog == ActiveDialog::OnboardingWizard && !ws.dialog_host.onboarding.applied {
        let committed = onboarding_dialog::OnboardingWizardDialogState::finalize_skip(
            ws.state.chrome.feature_visibility,
        );
        onboarding_dialog::commit_onboarding_visibility(ws, committed);
    }
    if closed_dialog == ActiveDialog::UpdateCheck {
        ws.dialog_host.update.cancel_active_download();
    }
}

fn cleanup_closed_dialog(
    ws: &mut AppWorkspaceView,
    closed_dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    cancel_pending_prompt_state_for_dialog(ws, closed_dialog, cx);
    if ws.state.chrome.active_dialog == closed_dialog {
        ws.state.chrome.active_dialog = ActiveDialog::None;
    }
    if ws.dialog_host.mounted_dialog == closed_dialog {
        ws.dialog_host.mounted_dialog = ActiveDialog::None;
    }
    if closed_dialog == ActiveDialog::Print {
        ws.dialog_host.release_print_preview();
    }
    if closed_dialog == ActiveDialog::SmartArt {
        ws.dialog_host.release_smartart_preview();
    }
    if closed_dialog == ActiveDialog::Equation {
        ws.dialog_host.release_equation_preview();
    }
    if closed_dialog == ActiveDialog::InsertBarcode {
        ws.dialog_host.release_barcode_preview();
    }
    if closed_dialog == ActiveDialog::ConvertToMasterDocument {
        ws.dialog_host.release_convert_master_previews();
    }
    focus_workspace_canvas_deferred(ws, window, cx);
    cx.notify();
    maybe_open_pending_startup_update(ws, closed_dialog, cx);
}

fn maybe_open_pending_startup_update(
    ws: &mut AppWorkspaceView,
    closed_dialog: ActiveDialog,
    cx: &mut Context<AppWorkspaceView>,
) {
    if closed_dialog != ActiveDialog::UpdateCheck
        && ws.state.chrome.active_dialog == ActiveDialog::None
        && let Some(update) = ws.dialog_host.update.pending_startup_update.take()
    {
        ws.dialog_host.update.phase = update_dialog::UpdateDialogPhase::Available(update);
        ws.dialog_host.update.triggered_manually = false;
        run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
            view.open_dialog_for_kind(ActiveDialog::UpdateCheck, ws_win, ws_cx);
        });
    }
}

pub(super) fn close_active_modal(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let closing_dialog = ws.dialog_host.mounted_dialog;
    ws.state.chrome.active_dialog = ActiveDialog::None;
    ws.dialog_host.release_print_preview();
    ws.dialog_host.release_smartart_preview();
    ws.dialog_host.release_equation_preview();
    ws.dialog_host.release_barcode_preview();
    ws.dialog_host.release_convert_master_previews();
    persist_and_close_dialog_window(ws, window, cx);
    focus_workspace_canvas_deferred(ws, window, cx);
    cx.notify();
    maybe_open_pending_startup_update(ws, closing_dialog, cx);
}

#[cfg(test)]
fn modal_body_max_height_px(viewport_height_px: f32) -> f32 {
    (viewport_height_px - 220.0).max(160.0)
}

fn execute_dialog_command_batch(
    cmds: &[CommandRequest],
    mut run_one: impl FnMut(&CommandRequest) -> Result<bool, String>,
    mut on_dirty: impl FnMut(),
) -> Result<(), String> {
    let mut dirty_layout = false;
    let mut result = Ok(());
    for req in cmds {
        match run_one(req) {
            Ok(changed) => {
                if changed {
                    dirty_layout = true;
                }
            }
            Err(err) => {
                result = Err(err);
                break;
            }
        }
    }
    if dirty_layout {
        on_dirty();
    }
    result
}

pub(super) fn apply_dialog_commands(
    ws: &mut AppWorkspaceView,
    cmds: &[CommandRequest],
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Result<(), String> {
    let mut dirty_layout = false;
    let result = execute_dialog_command_batch(
        cmds,
        |req| {
            let mut prepared = req.clone();
            if prepared.command.as_str() == "edit.paste"
                && !crate::ui::canvas::inject_os_clipboard_if_needed(ws, &mut prepared, cx)
            {
                return Err(ws
                    .state
                    .chrome
                    .last_status_banner
                    .clone()
                    .unwrap_or_else(|| "clipboard unavailable".to_owned()));
            }
            let out = ws
                .state
                .session
                .execute_command(prepared)
                .map_err(|e| e.to_string())?;
            Ok(out.changed)
        },
        || dirty_layout = true,
    );
    if dirty_layout {
        notify_workspace_document_mutated(ws, window, cx);
    }
    result
}

pub(super) fn notify_workspace_document_mutated(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    ws.invalidate_document_caches();
    if let Some(ws_handle) = ws.dialog_host.workspace_window_handle
        && ws_handle != window.window_handle()
    {
        run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
            view.canvas_view.update(ws_cx, |cv, cv_cx| {
                cv.notify_ime_and_selection(ws_win, cv_cx)
            });
        });
    } else {
        ws.canvas_view
            .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
    }
}

pub(super) fn apply_and_close_dialog(
    ws: &mut AppWorkspaceView,
    cmds: &[CommandRequest],
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match apply_dialog_commands(ws, cmds, window, cx) {
        Ok(()) => close_active_modal(ws, window, cx),
        Err(err) => {
            set_active_dialog_error(ws, err);
            cx.notify();
        }
    }
}

pub(crate) fn confirm_dialog_commands(
    host: &DialogHost,
    session: &EditorSession,
    dialog: ActiveDialog,
    cat: &Catalog,
) -> Option<Result<Vec<CommandRequest>, String>> {
    match dialog {
        ActiveDialog::Font => Some(host.font.validate_and_commands(cat)),
        ActiveDialog::Paragraph | ActiveDialog::Tabs => {
            Some(host.paragraph.validate_and_commands(cat))
        }
        ActiveDialog::BordersAndShading => Some(host.borders.validate_and_commands(cat)),
        ActiveDialog::PageBorders => Some(host.page_borders.validate_and_commands(cat)),
        ActiveDialog::PageSetup => Some(host.page_setup.validate_and_commands(cat)),
        ActiveDialog::TableProperties => {
            if host.table_props.has_table {
                Some(host.table_props.validate_and_commands(cat))
            } else {
                Some(host.insert_table.to_commands(cat))
            }
        }
        ActiveDialog::InsertTable => Some(host.insert_table.to_commands(cat)),
        ActiveDialog::Settings => Some(
            host.settings
                .build_commands_and_changes(cat)
                .map(|(cmds, _)| cmds),
        ),
        ActiveDialog::InsertSymbol => Some(host.insert_symbol.to_command(cat).map(|c| vec![c])),
        ActiveDialog::GoTo => Some(host.go_to.build_value_command(cat).map(|c| vec![c])),
        ActiveDialog::DocumentProperties => {
            Some(host.document_properties.to_command(cat).map(|c| vec![c]))
        }
        ActiveDialog::SplitCell => Some(host.split_cell.to_command(cat).map(|c| vec![c])),
        ActiveDialog::TableFormula => Some(host.table_formula.to_command(cat).map(|c| vec![c])),
        ActiveDialog::TableSort => Some(host.table_sort.to_command(cat).map(|c| vec![c])),
        ActiveDialog::ConvertTextTable { .. } => {
            Some(host.convert_text_table.to_command(cat).map(|c| vec![c]))
        }
        ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize => Some(host.image.validate_and_commands(cat)),
        ActiveDialog::CompressImage => Some(host.compress_image.validate_and_commands(cat)),
        ActiveDialog::InsertShape => Some(host.insert_shape.to_command(cat).map(|c| vec![c])),
        ActiveDialog::ShapeProperties => Some(host.shape_properties.validate_and_commands(cat)),
        ActiveDialog::SmartArt => Some(host.smart_art.to_command(cat).map(|c| vec![c])),
        ActiveDialog::InsertBarcode => Some(host.barcode.to_command(cat).map(|c| vec![c])),
        ActiveDialog::InsertMediaOle => Some(host.media_ole.to_commands(cat)),
        ActiveDialog::ContentControl => Some(host.content_control.to_commands(cat)),
        ActiveDialog::Hyperlink => Some(host.hyperlink.to_command(cat).map(|c| vec![c])),
        ActiveDialog::Bookmark => Some(host.bookmark.add_command(cat).map(|c| vec![c])),
        ActiveDialog::Equation => Some(host.equation.to_command(cat).map(|c| vec![c])),
        ActiveDialog::Watermark => Some(host.watermark.to_command(cat).map(|c| vec![c])),
        ActiveDialog::DropCap => Some(host.drop_cap.to_command(cat).map(|c| vec![c])),
        ActiveDialog::LineNumbers => Some(host.line_numbers.validate_and_commands(cat)),
        ActiveDialog::MultilevelList => Some(host.multilevel_list.to_command(cat).map(|c| vec![c])),
        ActiveDialog::Caption => Some(host.caption.to_command(cat).map(|c| vec![c])),
        ActiveDialog::TableOfFigures => Some(host.table_of_figures.to_command().map(|c| vec![c])),
        ActiveDialog::CrossReference => Some(host.cross_reference.to_command(cat).map(|c| vec![c])),
        ActiveDialog::MarkIndexEntry => Some(
            host.mark_index_entry
                .to_command(false, cat)
                .map(|c| vec![c]),
        ),
        ActiveDialog::MarkTocEntry => Some(host.mark_toc_entry.to_command(cat).map(|c| vec![c])),
        ActiveDialog::InsertIndex => Some(host.insert_index.to_command(cat).map(|c| vec![c])),
        ActiveDialog::InsertCitation => Some(host.insert_citation.to_command(cat).map(|c| vec![c])),
        ActiveDialog::PasteSpecial => Some(host.paste_special.to_command().map(|c| vec![c])),
        ActiveDialog::NewStyle => Some(host.new_style.to_command(cat).map(|c| vec![c])),
        ActiveDialog::ModifyStyle => {
            Some(host.modify_style.to_command(session, cat).map(|c| vec![c]))
        }
        ActiveDialog::TableStyle => Some(host.table_style.to_commands(cat)),
        ActiveDialog::Thesaurus => Some(host.thesaurus.to_replace_command(cat).map(|c| vec![c])),
        ActiveDialog::Hyphenation => Some(host.hyphenation.to_command(cat).map(|c| vec![c])),
        ActiveDialog::Language => Some(host.language.to_command(cat).map(|c| vec![c])),
        ActiveDialog::SaveNamedVersion => {
            Some(host.save_named_version.build_command(cat).map(|c| vec![c]))
        }
        ActiveDialog::ProtectDocument => Some(host.protect_document.to_command().map(|c| vec![c])),
        _ => None,
    }
}

fn confirm_non_form_dialog(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    let cat = catalog(ws.state.session.locale());
    match dialog {
        ActiveDialog::FindReplace { .. } => {
            find_replace::record_find_replace_history(ws, false);
            match ws
                .dialog_host
                .find_replace
                .step_match(&mut ws.state.session, true, cat)
            {
                Ok(()) => find_replace::sync_find_dialog_hit_in_workspace(ws, cx),
                Err(err) => ws.dialog_host.find_replace.error_message = Some(err),
            }
            cx.notify();
            false
        }
        ActiveDialog::ManageStyles => {
            if ws.dialog_host.manage_styles.has_pending_rename() {
                let cmd_res = ws.dialog_host.manage_styles.rename_selected_command(cat);
                style_dialogs::run_manage_styles_action(ws, window, cx, cmd_res);
            }
            false
        }
        ActiveDialog::Spelling => {
            if ws.dialog_host.spelling.current_span().is_none() {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                return true;
            }
            match ws
                .dialog_host
                .spelling
                .change_current(&mut ws.state.session)
            {
                Ok(()) => {
                    let next = ws.dialog_host.spelling.replacement_text.clone();
                    ws.dialog_host
                        .set_input_text("proof.replacement", &next, window, cx);
                    ws.invalidate_document_caches();
                }
                Err(err) => ws.dialog_host.spelling.error_message = Some(err),
            }
            cx.notify();
            false
        }
        ActiveDialog::Compliance => {
            if ws.dialog_host.compliance.active_tab
                == compliance_dialog::ComplianceDialogTab::Settings
            {
                match ws
                    .dialog_host
                    .compliance
                    .apply_settings(&mut ws.state.session)
                {
                    Ok(()) => {
                        ws.state.sync_chrome_from_session();
                        let _ = ws.state.settings.save(&ws.state.profile.settings_path());
                        ws.invalidate_document_caches();
                        ws.state.chrome.active_dialog = ActiveDialog::None;
                        ws.dialog_host.mounted_dialog = ActiveDialog::None;
                        cx.notify();
                        true
                    }
                    Err(err) => {
                        ws.dialog_host.compliance.error_message = Some(err);
                        cx.notify();
                        false
                    }
                }
            } else {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                true
            }
        }
        ActiveDialog::LanguagesOverview => {
            if ws.state.pending_language_save.is_some() {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
                    view.resume_save_after_languages_overview(ws_win, ws_cx);
                });
                true
            } else {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                true
            }
        }
        ActiveDialog::ComplianceCorrect => {
            match ws
                .dialog_host
                .compliance_correct
                .apply_fix(&mut ws.state.session)
            {
                Ok(()) => {
                    ws.invalidate_document_caches();
                    if ws.dialog_host.compliance_correct.return_to_overview {
                        compliance_dialog::finish_compliance_correct_dialog(ws, window, cx);
                        false
                    } else {
                        ws.state.chrome.active_dialog = ActiveDialog::None;
                        ws.dialog_host.mounted_dialog = ActiveDialog::None;
                        cx.notify();
                        true
                    }
                }
                Err(err) => {
                    ws.dialog_host.compliance_correct.error_message = Some(err);
                    cx.notify();
                    false
                }
            }
        }
        ActiveDialog::Print => {
            if !ws.dialog_host.print.is_printing {
                ws.trigger_async_print_submit(cx);
            }
            false
        }
        ActiveDialog::CompareDocuments => {
            if compare_dialog::execute_compare_dialog(ws, cat, cx) {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                cx.notify();
                true
            } else {
                false
            }
        }
        ActiveDialog::MergeDocuments => {
            if compare_dialog::execute_merge_dialog(ws, cat, cx) {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                cx.notify();
                true
            } else {
                false
            }
        }
        ActiveDialog::BatchExport => {
            if shell_dialogs::execute_batch_export_dialog(ws, cat) {
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                cx.notify();
                true
            } else {
                cx.notify();
                false
            }
        }
        ActiveDialog::ConvertToMasterDocument => {
            ws.start_convert_to_master_execution(window, cx);
            false
        }
        ActiveDialog::MasterApplyTemplate => {
            master_template_dialog::execute_master_apply_template_dialog(ws, cat, window, cx)
        }
        ActiveDialog::ConvertToMasterPrompt => false,
        ActiveDialog::MultiOpenPrompt => {
            if ws.dialog_host.multi_open_prompt.can_create_master() {
                ws.confirm_multi_open_create_master(window, cx);
            }
            false
        }
        ActiveDialog::PrivacyInspector => {
            privacy_dialogs::execute_privacy_strip_dialog(ws, cat, cx);
            false
        }
        ActiveDialog::Redaction => false,
        ActiveDialog::RecoveryPrompt => ws.state.chrome.pending_recovery_drafts.is_empty(),
        ActiveDialog::MarkdownSaveLossPrompt => {
            let allow_docx =
                ws.state.pending_markdown_save.as_ref().is_some_and(|p| {
                    !matches!(p.mode, crate::state::MarkdownSaveMode::Export { .. })
                });
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            run_on_workspace_window(ws, cx, move |view, ws_win, ws_cx| {
                if allow_docx {
                    view.redirect_pending_markdown_save_to_docx(ws_win, ws_cx);
                } else {
                    view.cancel_pending_markdown_save(ws_win, ws_cx);
                }
            });
            true
        }
        ActiveDialog::OdtSaveLossPrompt => {
            let allow_docx = ws
                .state
                .pending_odt_save
                .as_ref()
                .is_some_and(|p| !matches!(p.mode, crate::state::OdtSaveMode::Export { .. }));
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            run_on_workspace_window(ws, cx, move |view, ws_win, ws_cx| {
                if allow_docx {
                    view.redirect_pending_odt_save_to_docx(ws_win, ws_cx);
                } else {
                    view.cancel_pending_odt_save(ws_win, ws_cx);
                }
            });
            true
        }
        ActiveDialog::ExportLossPrompt => {
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
                view.redirect_pending_export_loss_to_docx(ws_win, ws_cx);
            });
            true
        }
        ActiveDialog::ColorPicker => color_picker::confirm_color_picker_dialog(ws, window, cx),
        ActiveDialog::UnsavedChangesPrompt => {
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
                view.resolve_unsaved_save(ws_win, ws_cx);
            });
            true
        }
        ActiveDialog::OnboardingWizard => {
            if ws.dialog_host.onboarding.is_last_step() {
                let committed = ws.dialog_host.onboarding.finalize_apply();
                onboarding_dialog::commit_onboarding_visibility(ws, committed);
                ws.state.chrome.active_dialog = ActiveDialog::None;
                ws.dialog_host.mounted_dialog = ActiveDialog::None;
                cx.notify();
                true
            } else {
                ws.dialog_host.onboarding.next_step();
                cx.notify();
                false
            }
        }
        ActiveDialog::EditionAction => {
            ws.execute_active_edition_action(window, cx);
            false
        }
        ActiveDialog::UpdateCheck => false,
        _ => {
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            true
        }
    }
}

fn confirm_active_dialog(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    if dialog == ActiveDialog::Language {
        return proofing_templates::confirm_language_dialog(ws, window, cx);
    }
    if dialog == ActiveDialog::NewStyle
        && style_format_editors::confirm_style_sub_editor(
            ws,
            style_format_editors::StyleEditorHostKind::New,
            window,
            cx,
        )
    {
        return false;
    }
    if dialog == ActiveDialog::ModifyStyle
        && style_format_editors::confirm_style_sub_editor(
            ws,
            style_format_editors::StyleEditorHostKind::Modify,
            window,
            cx,
        )
    {
        return false;
    }
    let cat = catalog(ws.state.session.locale());
    let Some(cmd_result) = confirm_dialog_commands(&ws.dialog_host, &ws.state.session, dialog, cat)
    else {
        return confirm_non_form_dialog(ws, dialog, window, cx);
    };
    let outcome = cmd_result.and_then(|cmds| {
        let res = apply_dialog_commands(ws, &cmds, window, cx);
        if res.is_ok() && dialog == ActiveDialog::SaveNamedVersion {
            ws.bump_version_history_epoch();
        }
        res
    });
    match outcome {
        Ok(()) => {
            handle_dialog_commit_side_effects(ws, dialog, window, cx);
            clear_dialog_validation_error(&mut ws.dialog_host, dialog);
            ws.state.chrome.active_dialog = ActiveDialog::None;
            ws.dialog_host.mounted_dialog = ActiveDialog::None;
            cx.notify();
            true
        }
        Err(err) => {
            set_active_dialog_error(ws, err);
            cx.notify();
            false
        }
    }
}

/// Confirms `dialog`, closes the active GPUI modal overlay on success, and restores canvas focus.
pub(super) fn confirm_and_close_dialog(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    if confirm_active_dialog(ws, dialog, window, cx) {
        close_active_modal(ws, window, cx);
        true
    } else {
        false
    }
}

#[cfg(test)]
fn confirm_dialog_state_transition(
    state: &mut crate::state::DocumentWindowState,
    host: &mut DialogHost,
    dialog: ActiveDialog,
) -> bool {
    let cat = catalog(state.session.locale());
    let Some(cmd_result) = confirm_dialog_commands(host, &state.session, dialog, cat) else {
        clear_dialog_validation_error(host, dialog);
        state.chrome.active_dialog = ActiveDialog::None;
        host.mounted_dialog = ActiveDialog::None;
        return true;
    };
    let outcome = cmd_result.and_then(|cmds| {
        execute_dialog_command_batch(
            &cmds,
            |req| {
                state
                    .session
                    .execute_command(req.clone())
                    .map(|o| o.changed)
                    .map_err(|e| e.to_string())
            },
            || {},
        )
    });
    match outcome {
        Ok(()) => {
            apply_confirmed_dialog_state_core(state, host, dialog);
            true
        }
        Err(err) => {
            if let Some(banner_err) = set_dialog_error_on_host(host, dialog, err) {
                state.chrome.last_status_banner = Some(banner_err);
            }
            false
        }
    }
}

fn apply_confirmed_dialog_state_core(
    state: &mut crate::state::DocumentWindowState,
    host: &mut DialogHost,
    dialog: ActiveDialog,
) {
    match dialog {
        ActiveDialog::Settings => {
            let changes = host.settings.host_changes();
            shell_dialogs::apply_settings_changes_to_state(state, &changes);
        }
        ActiveDialog::InsertSymbol => {
            let glyph = host.insert_symbol.selected_glyph.clone();
            if state.settings.record_recent_symbol(&glyph) {
                let _ = state.sync_and_persist_settings();
            }
        }
        ActiveDialog::InsertShape => {
            let template_id = host.insert_shape.template_id.clone();
            if state.settings.record_recent_shape(&template_id) {
                let _ = state.sync_and_persist_settings();
            }
        }
        ActiveDialog::PasteSpecial => {
            let chosen_mode = host.paste_special.mode.to_default_paste_mode();
            state.settings.last_paste_special_mode = Some(chosen_mode);
            if host.paste_special.use_as_default {
                state.settings.default_paste_mode = chosen_mode;
                state.settings.has_custom_default_paste_mode = true;
            } else {
                state.settings.has_custom_default_paste_mode = false;
            }
            let _ = state.sync_and_persist_settings();
        }
        _ => {}
    }
    clear_dialog_validation_error(host, dialog);
    state.chrome.active_dialog = ActiveDialog::None;
    host.mounted_dialog = ActiveDialog::None;
}

fn handle_dialog_commit_side_effects(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    apply_confirmed_dialog_state_core(&mut ws.state, &mut ws.dialog_host, dialog);
    match dialog {
        ActiveDialog::Settings => {
            shell_dialogs::sync_workspace_after_settings_commit(ws, window, cx);
        }
        ActiveDialog::GoTo => {
            ws.scroll_to_caret_after_navigation();
        }
        _ => {}
    }
}

fn set_dialog_error_on_host(
    h: &mut DialogHost,
    dialog: ActiveDialog,
    err: String,
) -> Option<String> {
    match dialog {
        ActiveDialog::Font => h.font.validation_error = Some(err),
        ActiveDialog::Paragraph | ActiveDialog::Tabs => h.paragraph.validation_error = Some(err),
        ActiveDialog::BordersAndShading => h.borders.validation_error = Some(err),
        ActiveDialog::PageBorders => h.page_borders.validation_error = Some(err),
        ActiveDialog::PageSetup => h.page_setup.validation_error = Some(err),
        ActiveDialog::TableProperties => h.table_props.validation_error = Some(err),
        ActiveDialog::SplitCell => h.split_cell.validation_error = Some(err),
        ActiveDialog::TableFormula => h.table_formula.validation_error = Some(err),
        ActiveDialog::TableSort => h.table_sort.validation_error = Some(err),
        ActiveDialog::ConvertTextTable { .. } => h.convert_text_table.validation_error = Some(err),
        ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize => {
            h.image.validation_error = Some(err);
        }
        ActiveDialog::CompressImage => h.compress_image.validation_error = Some(err),
        ActiveDialog::InsertShape => h.insert_shape.validation_error = Some(err),
        ActiveDialog::ShapeProperties => h.shape_properties.validation_error = Some(err),
        ActiveDialog::SmartArt => h.smart_art.validation_error = Some(err),
        ActiveDialog::InsertBarcode => h.barcode.validation_error = Some(err),
        ActiveDialog::InsertMediaOle => h.media_ole.validation_error = Some(err),
        ActiveDialog::ContentControl => h.content_control.validation_error = Some(err),
        ActiveDialog::Hyperlink => h.hyperlink.validation_error = Some(err),
        ActiveDialog::Bookmark => h.bookmark.validation_error = Some(err),
        ActiveDialog::Equation => h.equation.validation_error = Some(err),
        ActiveDialog::Watermark => h.watermark.validation_error = Some(err),
        ActiveDialog::DropCap => h.drop_cap.validation_error = Some(err),
        ActiveDialog::LineNumbers => h.line_numbers.validation_error = Some(err),
        ActiveDialog::MultilevelList => h.multilevel_list.validation_error = Some(err),
        ActiveDialog::Caption => h.caption.validation_error = Some(err),
        ActiveDialog::TableOfFigures => h.table_of_figures.validation_error = Some(err),
        ActiveDialog::CrossReference => h.cross_reference.validation_error = Some(err),
        ActiveDialog::MarkIndexEntry => h.mark_index_entry.validation_error = Some(err),
        ActiveDialog::MarkTocEntry => h.mark_toc_entry.validation_error = Some(err),
        ActiveDialog::InsertIndex => h.insert_index.validation_error = Some(err),
        ActiveDialog::ManageSources => h.manage_sources.validation_error = Some(err),
        ActiveDialog::InsertCitation => h.insert_citation.validation_error = Some(err),
        ActiveDialog::PasteSpecial => h.paste_special.validation_error = Some(err),
        ActiveDialog::FindReplace { .. } => h.find_replace.error_message = Some(err),
        ActiveDialog::NewStyle => h.new_style.validation_error = Some(err),
        ActiveDialog::ModifyStyle => h.modify_style.validation_error = Some(err),
        ActiveDialog::ManageStyles => h.manage_styles.validation_error = Some(err),
        ActiveDialog::TableStyle => h.table_style.validation_error = Some(err),
        ActiveDialog::Spelling => h.spelling.error_message = Some(err),
        ActiveDialog::Compliance => h.compliance.error_message = Some(err),
        ActiveDialog::ComplianceCorrect => h.compliance_correct.error_message = Some(err),
        ActiveDialog::LanguagesOverview => h.languages_overview.error_message = Some(err),
        ActiveDialog::Thesaurus => h.thesaurus.validation_error = Some(err),
        ActiveDialog::Hyphenation => h.hyphenation.validation_error = Some(err),
        ActiveDialog::Language => h.language.validation_error = Some(err),
        ActiveDialog::Print => h.print.validation_error = Some(err),
        ActiveDialog::CompareDocuments => {
            h.compare.validation_error = Some(err);
            h.compare.status_message = None;
        }
        ActiveDialog::MergeDocuments => {
            h.merge.validation_error = Some(err);
            h.merge.status_message = None;
        }
        ActiveDialog::PrivacyInspector => {
            h.privacy.validation_error = Some(err);
            h.privacy.status_message = None;
        }
        ActiveDialog::Redaction => {
            h.redaction.validation_error = Some(err);
            h.redaction.status_message = None;
        }
        ActiveDialog::SaveNamedVersion => h.save_named_version.validation_error = Some(err),
        ActiveDialog::ProtectDocument => h.protect_document.validation_error = Some(err),
        ActiveDialog::InsertTable => h.insert_table_error = Some(err),
        ActiveDialog::Settings => h.settings.validation_error = Some(err),
        ActiveDialog::InsertSymbol => h.insert_symbol.validation_error = Some(err),
        ActiveDialog::GoTo => h.go_to.validation_error = Some(err),
        ActiveDialog::DocumentProperties => h.document_properties.validation_error = Some(err),
        ActiveDialog::BatchExport => h.batch_export.validation_error = Some(err),
        ActiveDialog::ConvertToMasterDocument => {
            h.convert_master.validation_error = Some(err);
        }
        ActiveDialog::MasterApplyTemplate => {
            h.master_apply_template.validation_error = Some(err);
        }
        ActiveDialog::MultiOpenPrompt => {
            h.multi_open_prompt.validation_error = Some(err);
        }
        ActiveDialog::EditionAction => {
            h.edition_action.validation_error = Some(err);
            h.edition_action.result_message = None;
            h.edition_action.result_details.clear();
        }
        _ => return Some(err),
    }
    None
}

fn clear_dialog_validation_error(h: &mut DialogHost, dialog: ActiveDialog) {
    match dialog {
        ActiveDialog::Font => h.font.validation_error = None,
        ActiveDialog::Paragraph | ActiveDialog::Tabs => h.paragraph.validation_error = None,
        ActiveDialog::BordersAndShading => h.borders.validation_error = None,
        ActiveDialog::PageBorders => h.page_borders.validation_error = None,
        ActiveDialog::PageSetup => h.page_setup.validation_error = None,
        ActiveDialog::TableProperties => h.table_props.validation_error = None,
        ActiveDialog::SplitCell => h.split_cell.validation_error = None,
        ActiveDialog::TableFormula => h.table_formula.validation_error = None,
        ActiveDialog::TableSort => h.table_sort.validation_error = None,
        ActiveDialog::ConvertTextTable { .. } => h.convert_text_table.validation_error = None,
        ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize => {
            h.image.validation_error = None;
        }
        ActiveDialog::CompressImage => h.compress_image.validation_error = None,
        ActiveDialog::InsertShape => h.insert_shape.validation_error = None,
        ActiveDialog::ShapeProperties => h.shape_properties.validation_error = None,
        ActiveDialog::SmartArt => h.smart_art.validation_error = None,
        ActiveDialog::InsertBarcode => h.barcode.validation_error = None,
        ActiveDialog::InsertMediaOle => h.media_ole.validation_error = None,
        ActiveDialog::ContentControl => h.content_control.validation_error = None,
        ActiveDialog::Hyperlink => h.hyperlink.validation_error = None,
        ActiveDialog::Bookmark => h.bookmark.validation_error = None,
        ActiveDialog::Equation => h.equation.validation_error = None,
        ActiveDialog::Watermark => h.watermark.validation_error = None,
        ActiveDialog::DropCap => h.drop_cap.validation_error = None,
        ActiveDialog::LineNumbers => h.line_numbers.validation_error = None,
        ActiveDialog::MultilevelList => h.multilevel_list.validation_error = None,
        ActiveDialog::Caption => h.caption.validation_error = None,
        ActiveDialog::TableOfFigures => h.table_of_figures.validation_error = None,
        ActiveDialog::CrossReference => h.cross_reference.validation_error = None,
        ActiveDialog::MarkIndexEntry => h.mark_index_entry.validation_error = None,
        ActiveDialog::MarkTocEntry => h.mark_toc_entry.validation_error = None,
        ActiveDialog::InsertIndex => h.insert_index.validation_error = None,
        ActiveDialog::ManageSources => h.manage_sources.validation_error = None,
        ActiveDialog::InsertCitation => h.insert_citation.validation_error = None,
        ActiveDialog::PasteSpecial => h.paste_special.validation_error = None,
        ActiveDialog::FindReplace { .. } => h.find_replace.error_message = None,
        ActiveDialog::NewStyle => h.new_style.validation_error = None,
        ActiveDialog::ModifyStyle => h.modify_style.validation_error = None,
        ActiveDialog::ManageStyles => h.manage_styles.validation_error = None,
        ActiveDialog::TableStyle => h.table_style.validation_error = None,
        ActiveDialog::Spelling => h.spelling.error_message = None,
        ActiveDialog::Compliance => h.compliance.error_message = None,
        ActiveDialog::ComplianceCorrect => h.compliance_correct.error_message = None,
        ActiveDialog::LanguagesOverview => h.languages_overview.error_message = None,
        ActiveDialog::Thesaurus => h.thesaurus.validation_error = None,
        ActiveDialog::Hyphenation => h.hyphenation.validation_error = None,
        ActiveDialog::Language => {
            h.language.validation_error = None;
            h.language.pending_template_switch = None;
        }
        ActiveDialog::Print => h.print.validation_error = None,
        ActiveDialog::CompareDocuments => h.compare.validation_error = None,
        ActiveDialog::MergeDocuments => h.merge.validation_error = None,
        ActiveDialog::PrivacyInspector => h.privacy.validation_error = None,
        ActiveDialog::Redaction => h.redaction.validation_error = None,
        ActiveDialog::SaveNamedVersion => h.save_named_version.validation_error = None,
        ActiveDialog::ProtectDocument => h.protect_document.validation_error = None,
        ActiveDialog::InsertTable => h.insert_table_error = None,
        ActiveDialog::Settings => h.settings.validation_error = None,
        ActiveDialog::InsertSymbol => h.insert_symbol.validation_error = None,
        ActiveDialog::GoTo => h.go_to.validation_error = None,
        ActiveDialog::DocumentProperties => h.document_properties.validation_error = None,
        ActiveDialog::BatchExport => h.batch_export.validation_error = None,
        ActiveDialog::ConvertToMasterDocument => h.convert_master.validation_error = None,
        ActiveDialog::MasterApplyTemplate => h.master_apply_template.validation_error = None,
        ActiveDialog::MultiOpenPrompt => h.multi_open_prompt.validation_error = None,
        ActiveDialog::EditionAction => h.edition_action.validation_error = None,
        _ => {}
    }
}

fn set_active_dialog_error(ws: &mut AppWorkspaceView, err: String) {
    let active = ws.state.chrome.active_dialog;
    if let Some(banner_err) = set_dialog_error_on_host(&mut ws.dialog_host, active, err) {
        ws.state.chrome.last_status_banner = Some(banner_err);
    }
}

pub(super) fn open_templates_import_picker(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let st = crate::chrome_router::HostChromeRouter::import_styles_state(&ws.state.session);
    if !st.enabled {
        set_active_dialog_error(ws, st.disabled_reason);
        cx.notify();
        return;
    }
    close_active_modal(ws, window, cx);
    run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
        view.trigger_import_styles_dialog(ws_win, ws_cx);
    });
}

// --- Shared Widget Helpers (RTL-aware, shallow complexity) ---

pub(super) const fn dialog_single_line_input_padding_x_px(small: bool) -> f32 {
    if small { 4.0 } else { 5.0 }
}

pub(super) const fn dialog_single_line_input_metrics(small: bool) -> (f32, f32, f32) {
    if small {
        (1.65, 1.0, 1.35)
    } else {
        (1.9, 2.0, 1.4)
    }
}

pub(super) fn configure_dialog_single_line_input(mut input: Input, small: bool) -> Input {
    let pad_x_px = dialog_single_line_input_padding_x_px(small);
    let (height_rem, pad_y_px, line_height_mult) = dialog_single_line_input_metrics(small);
    // `Input::h` only affects multi-line editors; setting `style().size.height` applies
    // after `input_h`/`input_py` via `refine_style` so descenders never clip.
    input.style().size.height = Some(gpui_kit::rems(height_rem).into());
    input
        .px(px(pad_x_px))
        .py(px(pad_y_px))
        .line_height(gpui_kit::relative(line_height_mult))
}

pub(super) fn input_control(host: &DialogHost, key: &'static str, width_px: f32) -> AnyElement {
    input_control_disabled(host, key, width_px, false)
}

pub(super) fn input_control_disabled(
    host: &DialogHost,
    key: &'static str,
    width_px: f32,
    disabled: bool,
) -> AnyElement {
    let Some(entity) = host.inputs.get(key) else {
        return div()
            .w(px(width_px))
            .max_w_full()
            .h(px(30.0))
            .into_any_element();
    };
    configure_dialog_single_line_input(
        Input::new(entity)
            .w(px(width_px))
            .max_w_full()
            .disabled(disabled),
        false,
    )
    .into_any_element()
}

pub(super) fn input_control_full_width(host: &DialogHost, key: &'static str) -> AnyElement {
    input_control_full_width_disabled(host, key, false)
}

pub(super) fn input_control_full_width_disabled(
    host: &DialogHost,
    key: &'static str,
    disabled: bool,
) -> AnyElement {
    let Some(entity) = host.inputs.get(key) else {
        return div().w_full().h(px(30.0)).into_any_element();
    };
    configure_dialog_single_line_input(Input::new(entity).w_full().disabled(disabled), false)
        .into_any_element()
}

pub(super) fn section_heading(title: impl Into<SharedString>, cx: &App) -> AnyElement {
    div()
        .pt_1p5()
        .pb_0p5()
        .text_xs()
        .line_height(gpui_kit::relative(1.4))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(title.into())
        .into_any_element()
}

pub(super) fn form_row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .justify_between()
        .gap_3()
        .py_0p5()
        .w_full()
        .min_w_0()
        .child(
            div()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .min_w(px(116.0))
                .child(label.into()),
        )
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

pub(super) fn form_grid_pair(left: AnyElement, right: AnyElement, cx: &App) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .gap_4()
        .w_full()
        .min_w_0()
        .child(div().flex_1().min_w_0().child(left))
        .child(div().flex_1().min_w_0().child(right))
        .into_any_element()
}

pub(super) fn error_banner(msg: Option<&str>, cx: &App) -> Option<AnyElement> {
    let text = msg?;
    Some(
        div()
            .w_full()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().danger)
            .bg(cx.theme().danger.opacity(0.12))
            .text_xs()
            .text_color(cx.theme().foreground)
            .child(text.to_owned())
            .into_any_element(),
    )
}

pub(super) fn info_banner(msg: Option<&str>, cx: &App) -> Option<AnyElement> {
    let text = msg?;
    Some(
        div()
            .w_full()
            .px_3()
            .py_1p5()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().secondary)
            .text_xs()
            .text_color(cx.theme().foreground)
            .child(text.to_owned())
            .into_any_element(),
    )
}

pub(super) fn option_pill(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    selected: bool,
    _cx: &App,
) -> Button {
    let btn = Button::new(id)
        .small()
        .border_1()
        .h(gpui_kit::rems(1.9))
        .line_height(gpui_kit::relative(1.45))
        .px_3()
        .label(label.into());
    if selected {
        btn.primary()
    } else {
        btn.outline()
    }
}

pub(super) fn option_pill_with_mnemonic(
    id: impl Into<gpui_kit::ElementId>,
    target: Option<char>,
    label: &str,
    selected: bool,
    cx: &App,
) -> Button {
    let btn = mnemonics::button_with_mnemonic(
        id,
        target,
        label,
        mnemonics::current_dialog_show_mnemonics(),
        cx,
    )
    .small()
    .border_1()
    .h(gpui_kit::rems(1.9))
    .line_height(gpui_kit::relative(1.45))
    .px_3();
    if selected {
        btn.primary()
    } else {
        btn.outline()
    }
}

pub(super) fn option_pill_with_icon(
    id: impl Into<gpui_kit::ElementId>,
    icon: IconName,
    label: impl Into<SharedString>,
    selected: bool,
    cx: &App,
) -> Button {
    option_pill(id, label, selected, cx).icon(lucide_15_icon(icon))
}

pub(super) fn option_pill_with_icon_and_mnemonic(
    id: impl Into<gpui_kit::ElementId>,
    icon: IconName,
    target: Option<char>,
    label: &str,
    selected: bool,
    cx: &App,
) -> Button {
    option_pill_with_mnemonic(id, target, label, selected, cx).icon(lucide_15_icon(icon))
}

/// Threshold above which dropdown popup menus cap height and enable vertical scrolling.
pub(super) const DROPDOWN_SCROLL_THRESHOLD: usize = 8;
/// Maximum popup menu height when scrolling is enabled.
pub(super) const DROPDOWN_MAX_HEIGHT_PX: f32 = 280.0;
/// Right gutter reserved on scrollable dropdown items so the vertical scrollbar never overlays text.
pub(super) const DROPDOWN_SCROLLBAR_GUTTER_PX: f32 = 16.0;

#[must_use]
pub(super) const fn dropdown_scroll_max_height(option_count: usize) -> Option<f32> {
    if option_count > DROPDOWN_SCROLL_THRESHOLD {
        Some(DROPDOWN_MAX_HEIGHT_PX)
    } else {
        None
    }
}

#[must_use]
pub(super) const fn dropdown_item_right_padding(option_count: usize) -> f32 {
    if dropdown_scroll_max_height(option_count).is_some() {
        DROPDOWN_SCROLLBAR_GUTTER_PX
    } else {
        0.0
    }
}

#[must_use]
pub(super) fn resolve_disabled_flags(option_count: usize, disabled: &[bool]) -> Vec<bool> {
    (0..option_count)
        .map(|idx| disabled.get(idx).copied().unwrap_or(false))
        .collect()
}

#[must_use]
pub(super) fn selected_option_label<T: PartialEq>(options: &[(T, String)], selected: &T) -> String {
    options
        .iter()
        .find(|(val, _)| val == selected)
        .or_else(|| options.first())
        .map_or_else(String::new, |(_, label)| label.clone())
}

#[must_use]
pub(super) fn selected_option_label_by_index(
    labels: &[String],
    selected_index: Option<usize>,
) -> String {
    selected_index
        .and_then(|idx| labels.get(idx))
        .or_else(|| labels.first())
        .cloned()
        .unwrap_or_default()
}

#[must_use]
pub(super) const fn radio_horizontal_for_narrow_pane(option_count: usize) -> bool {
    option_count <= 2
}

fn build_radio_group<T: PartialEq + Copy + Send + Sync + 'static>(
    id: impl Into<gpui_kit::ElementId>,
    radios: impl IntoIterator<Item = Radio>,
    values: Vec<T>,
    selected_index: Option<usize>,
    horizontal: bool,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let group = if horizontal {
        RadioGroup::horizontal(id).w_full().min_w_0().flex_wrap()
    } else {
        RadioGroup::vertical(id).w_full().min_w_0()
    };
    group
        .selected_index(selected_index)
        .children(radios)
        .on_change(move |idx, window, app| {
            if let Some(&val) = values.get(*idx) {
                on_select(val, window, app);
            }
        })
        .into_any_element()
}

pub(super) fn render_radio_selector<T: PartialEq + Copy + Send + Sync + 'static>(
    id: impl Into<gpui_kit::ElementId>,
    options: &[(T, String)],
    selected: T,
    horizontal: bool,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    render_radio_selector_with_disabled(id, options, selected, horizontal, &[], on_select, cx)
}

pub(super) fn render_radio_selector_with_disabled<T: PartialEq + Copy + Send + Sync + 'static>(
    id: impl Into<gpui_kit::ElementId>,
    options: &[(T, String)],
    selected: T,
    horizontal: bool,
    disabled: &[bool],
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    _cx: &App,
) -> AnyElement {
    let selected_index = options.iter().position(|(val, _)| *val == selected);
    let disabled_flags = resolve_disabled_flags(options.len(), disabled);
    let values: Vec<T> = options.iter().map(|(val, _)| *val).collect();
    let radios =
        options
            .iter()
            .zip(disabled_flags)
            .enumerate()
            .map(|(idx, ((_, label), is_disabled))| {
                Radio::new(idx).label(label.clone()).disabled(is_disabled)
            });
    build_radio_group(id, radios, values, selected_index, horizontal, on_select)
}

pub(super) fn render_radio_selector_with_icons<T: PartialEq + Copy + Send + Sync + 'static>(
    id: impl Into<gpui_kit::ElementId>,
    options: &[(T, IconName, String)],
    selected: T,
    horizontal: bool,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let selected_index = options.iter().position(|(val, _, _)| *val == selected);
    let values: Vec<T> = options.iter().map(|(val, _, _)| *val).collect();
    let radios = options.iter().enumerate().map(|(idx, (_, icon, label))| {
        Radio::new(idx).accessibility_label(label.clone()).child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1p5()
                .line_height(gpui_kit::relative(1.4))
                .child(lucide_15_icon(*icon))
                .child(label.clone()),
        )
    });
    build_radio_group(id, radios, values, selected_index, horizontal, on_select)
}

pub(crate) fn dropdown_presets_with_custom<T: PartialEq>(
    presets: &[(T, String)],
    current: &T,
    custom_label: &str,
) -> (Vec<String>, usize) {
    let mut labels: Vec<String> = presets.iter().map(|(_, label)| label.clone()).collect();
    if let Some(idx) = presets.iter().position(|(val, _)| val == current) {
        (labels, idx)
    } else {
        labels.push(custom_label.to_owned());
        let custom_idx = labels.len() - 1;
        (labels, custom_idx)
    }
}

pub(super) fn render_dropdown_selector<T: PartialEq + Copy + Send + Sync + 'static>(
    id: impl Into<gpui_kit::ElementId>,
    options: &[(T, String)],
    selected: T,
    min_width_px: f32,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    render_dropdown_selector_disabled(id, options, selected, false, min_width_px, on_select, cx)
}

pub(super) fn render_dropdown_selector_disabled<T: PartialEq + Copy + Send + Sync + 'static>(
    id: impl Into<gpui_kit::ElementId>,
    options: &[(T, String)],
    selected: T,
    disabled: bool,
    min_width_px: f32,
    on_select: impl Fn(T, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let current_label = selected_option_label(options, &selected);
    let selected_index = options.iter().position(|(val, _)| *val == selected);
    let labels: Vec<String> = options.iter().map(|(_, label)| label.clone()).collect();
    let values: Vec<T> = options.iter().map(|(val, _)| *val).collect();
    render_dropdown_menu_with_label(
        id,
        current_label,
        &labels,
        selected_index,
        disabled,
        min_width_px,
        move |idx, window, app| {
            if let Some(&val) = values.get(idx) {
                on_select(val, window, app);
            }
        },
        cx,
    )
}

pub(super) fn render_dropdown_index_selector(
    id: impl Into<gpui_kit::ElementId>,
    labels: &[String],
    selected_index: Option<usize>,
    min_width_px: f32,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let current_label = selected_option_label_by_index(labels, selected_index);
    render_dropdown_menu_with_label(
        id,
        current_label,
        labels,
        selected_index,
        false,
        min_width_px,
        on_select,
        cx,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_dropdown_menu_with_label(
    id: impl Into<gpui_kit::ElementId>,
    current_label: String,
    labels: &[String],
    selected_index: Option<usize>,
    disabled: bool,
    min_width_px: f32,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let menu_labels = labels.to_vec();
    let on_select = Rc::new(on_select);
    Button::new(id)
        .small()
        .outline()
        .min_w(px(min_width_px))
        .max_w_full()
        .h(gpui_kit::rems(1.9))
        .disabled(disabled || menu_labels.is_empty())
        .accessibility_label(current_label.clone())
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_xs()
                        .line_height(gpui_kit::relative(1.45))
                        .child(current_label),
                )
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            let max_h = dropdown_scroll_max_height(menu_labels.len());
            let right_pad = dropdown_item_right_padding(menu_labels.len());
            if let Some(cap) = max_h {
                menu = menu.scrollable(true).max_h(px(cap));
            }
            for (idx, label) in menu_labels.iter().enumerate() {
                let is_sel = selected_index == Some(idx);
                let cb = Rc::clone(&on_select);
                let item = if right_pad > 0.0 {
                    let text = label.clone();
                    PopupMenuItem::element(move |_, _| {
                        div()
                            .flex_1()
                            .min_w_0()
                            .pr(px(right_pad))
                            .line_height(gpui_kit::relative(1.35))
                            .child(text.clone())
                    })
                } else {
                    PopupMenuItem::new(label.clone())
                };
                menu = menu.item(item.checked(is_sel).on_click(move |_, window, app| {
                    cb(idx, window, app);
                }));
            }
            menu
        })
        .into_any_element()
}

pub(super) fn icon_only_option_pill(
    id: impl Into<gpui_kit::ElementId>,
    icon: IconName,
    tooltip_label: impl Into<SharedString>,
    selected: bool,
    _cx: &App,
) -> Button {
    let label: SharedString = tooltip_label.into();
    let btn = Button::new(id)
        .small()
        .border_1()
        .h(gpui_kit::rems(1.9))
        .icon(lucide_15_icon(icon))
        .tooltip(label.clone())
        .accessibility_label(label);
    if selected {
        btn.primary()
    } else {
        btn.outline()
    }
}

#[must_use]
pub(super) fn horizontal_align_icon(val: &str) -> IconName {
    match val {
        "center" => IconName::TextAlignCenter,
        "right" | "end" => IconName::TextAlignEnd,
        "both" | "justify" | "distribute" => IconName::TextAlignJustify,
        "decimal" => IconName::Hash,
        "bar" => IconName::SeparatorVertical,
        _ => IconName::TextAlignStart,
    }
}

#[must_use]
pub(super) fn vertical_align_icon(val: &str) -> IconName {
    match val {
        "center" | "middle" => IconName::AlignVerticalJustifyCenter,
        "bottom" => IconName::AlignVerticalJustifyEnd,
        "both" | "justify" => IconName::AlignVerticalSpaceBetween,
        _ => IconName::AlignVerticalJustifyStart,
    }
}

pub(super) fn render_checkbox_line<F>(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    on_toggle: F,
) -> AnyElement
where
    F: Fn(&bool, &mut Window, &mut App) + 'static,
{
    render_checkbox_line_disabled(id, label, checked, false, on_toggle)
}

pub(super) fn render_checkbox_line_disabled<F>(
    id: impl Into<gpui_kit::ElementId>,
    label: impl Into<SharedString>,
    checked: bool,
    disabled: bool,
    on_toggle: F,
) -> AnyElement
where
    F: Fn(&bool, &mut Window, &mut App) + 'static,
{
    let label_str: SharedString = label.into();
    Checkbox::new(id)
        .checked(checked)
        .disabled(disabled)
        .accessibility_label(label_str.clone())
        .child(
            div()
                .w_full()
                .line_height(gpui_kit::relative(1.45))
                .pb(px(2.0))
                .child(label_str),
        )
        .on_click(on_toggle)
        .into_any_element()
}

pub(super) fn dialog_footer_ok_cancel<F1, F2>(
    cat: &Catalog,
    cx: &App,
    on_ok: F1,
    on_cancel: F2,
) -> AnyElement
where
    F1: Fn(&mut Window, &mut App) + 'static,
    F2: Fn(&mut Window, &mut App) + 'static,
{
    let show_mnemonics = mnemonics::current_dialog_show_mnemonics();
    h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .gap_3()
        .w_full()
        .child(
            mnemonics::button_with_mnemonic(
                "dlg-cancel",
                Some('C'),
                &cat.translate("common.cancel"),
                show_mnemonics,
                cx,
            )
            .outline()
            .on_click(move |_, window, app| on_cancel(window, app)),
        )
        .child(
            mnemonics::button_with_mnemonic(
                "dlg-apply",
                Some('A'),
                &cat.translate("common.apply"),
                show_mnemonics,
                cx,
            )
            .primary()
            .on_click(move |_, window, app| on_ok(window, app)),
        )
        .into_any_element()
}

pub(super) fn dialog_footer_close_only<F>(cat: &Catalog, cx: &App, on_close: F) -> AnyElement
where
    F: Fn(&mut Window, &mut App) + 'static,
{
    let show_mnemonics = mnemonics::current_dialog_show_mnemonics();
    h_flex()
        .flex_row_dir(cx)
        .justify_flex_end()
        .w_full()
        .child(
            mnemonics::button_with_mnemonic(
                "dlg-close",
                Some('C'),
                &cat.translate("common.close"),
                show_mnemonics,
                cx,
            )
            .primary()
            .on_click(move |_, window, app| on_close(window, app)),
        )
        .into_any_element()
}

// --- Blur Normalization & Parsing/Formatting Utilities ---

struct BlurSyncOutcome {
    normalized: String,
    paired: Option<(&'static str, String)>,
}

fn normalize_length_str(text: &mut String, default_unit: LengthUnit) -> Option<String> {
    let pt = eval_length_pt(text, default_unit).ok()?;
    let formatted = format_length(pt, default_unit);
    *text = formatted.clone();
    Some(formatted)
}

fn normalize_angle_str(text: &mut String) -> Option<String> {
    let deg = eval_angle_deg(text).ok()?;
    let formatted = format_angle_deg(deg);
    *text = formatted.clone();
    Some(formatted)
}

fn normalize_percent_str(text: &mut String) -> Option<String> {
    let pct = eval_percent(text).ok()?;
    let formatted = format_percent(pct);
    *text = formatted.clone();
    Some(formatted)
}

fn normalize_usize_str(text: &mut String, min: usize, max: usize) -> Option<String> {
    let val = eval_integer_usize(text)
        .ok()
        .filter(|v| (min..=max).contains(v))?;
    let formatted = val.to_string();
    *text = formatted.clone();
    Some(formatted)
}

fn normalize_col_widths_str(text: &mut String, default_unit: LengthUnit) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut normalized = Vec::new();
    for part in split_measurement_list(trimmed) {
        let pt = eval_length_pt(part, default_unit).ok()?;
        normalized.push(format_length(pt, default_unit));
    }
    let joined = normalized.join(", ");
    *text = joined.clone();
    Some(joined)
}

fn normalize_para_line_str(para: &mut formatting_dialogs::ParagraphDialogState) -> Option<String> {
    if para.line_rule == "auto" {
        let mult = eval_scalar(&para.line_value_text).ok()?;
        let formatted = format_num_trim(mult);
        para.line_value_text = formatted.clone();
        Some(formatted)
    } else {
        normalize_length_str(&mut para.line_value_text, LengthUnit::Pt)
    }
}

fn normalize_image_dimension(
    img: &mut formatting_dialogs::ImageDialogState,
    width_changed: bool,
) -> Option<BlurSyncOutcome> {
    let unit = img.unit.to_length_unit();
    let ratio_active =
        img.lock_aspect_ratio && img.aspect_ratio.is_finite() && img.aspect_ratio > 0.0;
    if width_changed {
        let pt = eval_length_pt(&img.width_pt_text, unit)
            .ok()
            .filter(|v| *v > 0.0)?;
        let normalized = format_length(pt, unit);
        img.width_pt_text = normalized.clone();
        let paired = ratio_active.then(|| {
            let h_norm = format_length(pt / img.aspect_ratio, unit);
            img.height_pt_text = h_norm.clone();
            ("image.height", h_norm)
        });
        Some(BlurSyncOutcome { normalized, paired })
    } else {
        let pt = eval_length_pt(&img.height_pt_text, unit)
            .ok()
            .filter(|v| *v > 0.0)?;
        let normalized = format_length(pt, unit);
        img.height_pt_text = normalized.clone();
        let paired = ratio_active.then(|| {
            let w_norm = format_length(pt * img.aspect_ratio, unit);
            img.width_pt_text = w_norm.clone();
            ("image.width", w_norm)
        });
        Some(BlurSyncOutcome { normalized, paired })
    }
}

pub(crate) fn normalize_host_field_on_blur(
    h: &mut DialogHost,
    key: &str,
) -> Option<(String, Option<(&'static str, String)>)> {
    let para_u = h.paragraph.indent_unit();
    let page_u = h.page_setup.unit();
    let tbl_u = h.table_props.unit();
    let tab_u = h.tabs.unit();
    let single = match key {
        "font.size" => normalize_length_str(&mut h.font.size_pt_text, LengthUnit::Pt),
        "font.letter_spacing" => {
            normalize_length_str(&mut h.font.letter_spacing_text, LengthUnit::Pt)
        }
        "font.position" => normalize_length_str(&mut h.font.position_text, LengthUnit::Pt),
        "font.char_scale" => normalize_percent_str(&mut h.font.char_scale_pct_text),
        "font.kerning_min" => normalize_length_str(&mut h.font.kerning_min_pt_text, LengthUnit::Pt),
        "para.left" => normalize_length_str(&mut h.paragraph.left_indent_pt_text, para_u),
        "para.right" => normalize_length_str(&mut h.paragraph.right_indent_pt_text, para_u),
        "para.special" => normalize_length_str(&mut h.paragraph.special_by_pt_text, para_u),
        "para.before" => {
            normalize_length_str(&mut h.paragraph.space_before_pt_text, LengthUnit::Pt)
        }
        "para.after" => normalize_length_str(&mut h.paragraph.space_after_pt_text, LengthUnit::Pt),
        "para.line" => normalize_para_line_str(&mut h.paragraph),
        "para.font_size" => {
            normalize_length_str(&mut h.paragraph.font.size_pt_text, LengthUnit::Pt)
        }
        "para.font_ls" => {
            normalize_length_str(&mut h.paragraph.font.letter_spacing_text, LengthUnit::Pt)
        }
        "para.font_pos" => {
            normalize_length_str(&mut h.paragraph.font.position_text, LengthUnit::Pt)
        }
        "para.bdr_width" => Some(format_length(
            f64::from(h.paragraph.borders.width_eighths_pt) / 8.0,
            LengthUnit::Pt,
        )),
        "para.tab_pos" => normalize_length_str(&mut h.paragraph.tabs.position_pt_text, para_u),
        "para.tab_default" => normalize_length_str(&mut h.paragraph.default_tab_stop_text, para_u),
        "para.pad_top" => normalize_length_str(&mut h.paragraph.pad_top_pt_text, LengthUnit::Pt),
        "para.pad_bottom" => {
            normalize_length_str(&mut h.paragraph.pad_bottom_pt_text, LengthUnit::Pt)
        }
        "para.pad_left" => normalize_length_str(&mut h.paragraph.pad_left_pt_text, LengthUnit::Pt),
        "para.pad_right" => {
            normalize_length_str(&mut h.paragraph.pad_right_pt_text, LengthUnit::Pt)
        }
        "tabs.pos" => normalize_length_str(&mut h.tabs.position_pt_text, tab_u),
        "borders.width" => Some(format_length(
            f64::from(h.borders.width_eighths_pt) / 8.0,
            LengthUnit::Pt,
        )),
        "page_borders.width" => Some(format_length(
            f64::from(h.page_borders.width_eighths_pt) / 8.0,
            LengthUnit::Pt,
        )),
        "page.width" => normalize_length_str(&mut h.page_setup.width_in_text, page_u),
        "page.height" => normalize_length_str(&mut h.page_setup.height_in_text, page_u),
        "page.m_top" => normalize_length_str(&mut h.page_setup.margin_top_in_text, page_u),
        "page.m_bottom" => normalize_length_str(&mut h.page_setup.margin_bottom_in_text, page_u),
        "page.m_left" => normalize_length_str(&mut h.page_setup.margin_left_in_text, page_u),
        "page.m_right" => normalize_length_str(&mut h.page_setup.margin_right_in_text, page_u),
        "page.gutter" => normalize_length_str(&mut h.page_setup.gutter_text, page_u),
        "page.cols_space" => normalize_length_str(&mut h.page_setup.columns_space_text, page_u),
        "page_borders.space" => {
            normalize_length_str(&mut h.page_borders.space_pt_text, LengthUnit::Pt)
        }
        "watermark.pic_scale" => {
            if h.watermark
                .picture_scale_pct
                .trim()
                .eq_ignore_ascii_case("auto")
            {
                None
            } else {
                normalize_percent_str(&mut h.watermark.picture_scale_pct)
            }
        }
        "table.width" => normalize_length_str(&mut h.table_props.table_width_pt_text, tbl_u),
        "table.insert_width" => normalize_length_str(
            &mut h.insert_table.width_pt_text,
            h.insert_table.measurement_system.default_length_unit(),
        ),
        "table.col_widths" => {
            normalize_col_widths_str(&mut h.table_props.column_widths_pt_text, tbl_u)
        }
        "image.width" => {
            let out = normalize_image_dimension(&mut h.image, true)?;
            return Some((out.normalized, out.paired));
        }
        "image.height" => {
            let out = normalize_image_dimension(&mut h.image, false)?;
            return Some((out.normalized, out.paired));
        }
        "image.rot" => normalize_angle_str(&mut h.image.rotation_deg_text),
        "image.crop_l" => normalize_percent_str(&mut h.image.crop_left_pct_text),
        "image.crop_t" => normalize_percent_str(&mut h.image.crop_top_pct_text),
        "image.crop_r" => normalize_percent_str(&mut h.image.crop_right_pct_text),
        "image.crop_b" => normalize_percent_str(&mut h.image.crop_bottom_pct_text),
        "compress.quality" => normalize_usize_str(&mut h.compress_image.jpeg_quality_text, 10, 100),
        "compress.custom_ppi" => {
            normalize_usize_str(&mut h.compress_image.custom_ppi_text, 1, 2400)
        }
        "shape.stroke_width" => {
            normalize_length_str(&mut h.shape_properties.stroke_width_pt_text, LengthUnit::Pt)
        }
        "shape.margin_l" => {
            normalize_length_str(&mut h.shape_properties.margin_left_pt_text, LengthUnit::Pt)
        }
        "shape.margin_t" => {
            normalize_length_str(&mut h.shape_properties.margin_top_pt_text, LengthUnit::Pt)
        }
        "shape.margin_r" => {
            normalize_length_str(&mut h.shape_properties.margin_right_pt_text, LengthUnit::Pt)
        }
        "shape.margin_b" => normalize_length_str(
            &mut h.shape_properties.margin_bottom_pt_text,
            LengthUnit::Pt,
        ),
        "style.new_size" => normalize_length_str(&mut h.new_style.font_size_pt, LengthUnit::Pt),
        "style.new_before" => {
            normalize_length_str(&mut h.new_style.space_before_pt, LengthUnit::Pt)
        }
        "style.new_after" => normalize_length_str(&mut h.new_style.space_after_pt, LengthUnit::Pt),
        "style.mod_size" => normalize_length_str(&mut h.modify_style.font_size_pt, LengthUnit::Pt),
        "style.mod_before" => {
            normalize_length_str(&mut h.modify_style.space_before_pt, LengthUnit::Pt)
        }
        "style.mod_after" => {
            normalize_length_str(&mut h.modify_style.space_after_pt, LengthUnit::Pt)
        }
        "dropcap.distance" => {
            normalize_length_str(&mut h.drop_cap.distance_pt_text, LengthUnit::Pt)
        }
        "ln.distance" => {
            normalize_length_str(&mut h.line_numbers.from_text_pt_text, LengthUnit::Pt)
        }
        "find.fmt_size" => {
            if h.find_replace.find_font_size_text.trim().is_empty() {
                None
            } else {
                let norm =
                    normalize_length_str(&mut h.find_replace.find_font_size_text, LengthUnit::Pt)?;
                h.find_replace.set_find_font_size_text(norm.clone());
                Some(norm)
            }
        }
        "find.rep_size" => {
            if h.find_replace.replace_font_size_text.trim().is_empty() {
                None
            } else {
                let norm = normalize_length_str(
                    &mut h.find_replace.replace_font_size_text,
                    LengthUnit::Pt,
                )?;
                h.find_replace.set_replace_font_size_text(norm.clone());
                Some(norm)
            }
        }
        "settings.lt_timeout" => normalize_usize_str(
            &mut h.settings.languagetool_timeout_ms_text,
            usize::try_from(rocx_contracts::LanguageToolConfig::MIN_TIMEOUT_MS).unwrap_or(100),
            usize::try_from(rocx_contracts::LanguageToolConfig::MAX_TIMEOUT_MS).unwrap_or(30_000),
        ),
        "hyph.zone" => normalize_length_str(&mut h.hyphenation.zone_pt_text, LengthUnit::Pt),
        "hyph.consecutive" => normalize_usize_str(
            &mut h.hyphenation.consecutive_limit_text,
            0,
            usize::from(rocx_contracts::HyphenationSettings::MAX_CONSECUTIVE_LIMIT),
        ),
        "hyph.min_word" => normalize_usize_str(
            &mut h.hyphenation.min_word_length_text,
            usize::from(rocx_contracts::HyphenationSettings::MIN_WORD_LENGTH),
            usize::from(rocx_contracts::HyphenationSettings::MAX_WORD_LENGTH),
        ),
        "hyph.min_leading" => normalize_usize_str(
            &mut h.hyphenation.min_leading_chars_text,
            usize::from(rocx_contracts::HyphenationSettings::MIN_EDGE_CHARS),
            usize::from(rocx_contracts::HyphenationSettings::MAX_EDGE_CHARS),
        ),
        "hyph.min_trailing" => normalize_usize_str(
            &mut h.hyphenation.min_trailing_chars_text,
            usize::from(rocx_contracts::HyphenationSettings::MIN_EDGE_CHARS),
            usize::from(rocx_contracts::HyphenationSettings::MAX_EDGE_CHARS),
        ),
        "hyph.ws_min" => normalize_percent_str(&mut h.hyphenation.word_spacing_min_text),
        "hyph.ws_desired" => normalize_percent_str(&mut h.hyphenation.word_spacing_desired_text),
        "hyph.ws_max" => normalize_percent_str(&mut h.hyphenation.word_spacing_max_text),
        _ => None,
    }?;
    Some((single, None))
}

fn normalize_dialog_input_on_blur(
    view: &mut AppWorkspaceView,
    key: &'static str,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if key.starts_with("cp.") {
        color_picker::sync_color_picker_inputs(view, window, cx);
        cx.notify();
        return;
    }
    let Some((normalized, paired)) = normalize_host_field_on_blur(&mut view.dialog_host, key)
    else {
        return;
    };
    let is_image_dim = matches!(key, "image.width" | "image.height");
    if is_image_dim {
        view.dialog_host.syncing_image_dimensions = true;
    }
    view.dialog_host
        .set_input_text(key, &normalized, window, cx);
    if let Some((paired_key, paired_val)) = paired {
        view.dialog_host
            .set_input_text(paired_key, &paired_val, window, cx);
    }
    if is_image_dim {
        view.dialog_host.syncing_image_dimensions = false;
    }
    if matches!(key, "compress.quality" | "compress.custom_ppi") {
        view.dialog_host
            .compress_image
            .refresh_preview(&view.state.session);
    }
    cx.notify();
}

pub(super) fn cmd_req(command: &'static str, params: Value) -> CommandRequest {
    let id = CommandId::new(command).expect("static valid command id");
    CommandRequest::new(id, params)
}

pub(super) fn fmt_key(cat: &Catalog, key: &str, params: &[(&str, &str)]) -> String {
    cat.format(key, params)
        .unwrap_or_else(|_| cat.translate(key))
}

pub(super) fn parse_bounded_length_pt(
    raw: &str,
    default_unit: LengthUnit,
    min_pt: f64,
    max_pt: f64,
    cat: &Catalog,
) -> Result<f64, String> {
    const BOUND_EPS_PT: f64 = 1e-2;
    let val = eval_length_pt(raw, default_unit)
        .map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if !val.is_finite() {
        return Err(cat.translate("dialogs.validation.invalidNumber"));
    }
    if val < min_pt - BOUND_EPS_PT || val > max_pt + BOUND_EPS_PT {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[
                ("min", &format_length(min_pt, default_unit)),
                ("max", &format_length(max_pt, default_unit)),
            ],
        ));
    }
    Ok(val.clamp(min_pt, max_pt))
}

pub(super) fn parse_bounded_angle_deg(
    raw: &str,
    min_deg: f64,
    max_deg: f64,
    cat: &Catalog,
) -> Result<f64, String> {
    const BOUND_EPS: f64 = 1e-4;
    let val = eval_angle_deg(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if !val.is_finite() {
        return Err(cat.translate("dialogs.validation.invalidNumber"));
    }
    if val < min_deg - BOUND_EPS || val > max_deg + BOUND_EPS {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[
                ("min", &format_angle_deg(min_deg)),
                ("max", &format_angle_deg(max_deg)),
            ],
        ));
    }
    Ok(val.clamp(min_deg, max_deg))
}

pub(super) fn parse_bounded_percent(
    raw: &str,
    min_pct: f64,
    max_pct: f64,
    cat: &Catalog,
) -> Result<f64, String> {
    const BOUND_EPS: f64 = 1e-4;
    let val = eval_percent(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if !val.is_finite() {
        return Err(cat.translate("dialogs.validation.invalidNumber"));
    }
    if val < min_pct - BOUND_EPS || val > max_pct + BOUND_EPS {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[
                ("min", &format_percent(min_pct)),
                ("max", &format_percent(max_pct)),
            ],
        ));
    }
    Ok(val.clamp(min_pct, max_pct))
}

pub(super) fn parse_bounded_f64(
    raw: &str,
    min: f64,
    max: f64,
    cat: &Catalog,
) -> Result<f64, String> {
    let val = eval_scalar(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if !val.is_finite() {
        return Err(cat.translate("dialogs.validation.invalidNumber"));
    }
    if val < min || val > max {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[
                ("min", &format_num_trim(min)),
                ("max", &format_num_trim(max)),
            ],
        ));
    }
    Ok(val)
}

pub(super) fn parse_bounded_usize(
    raw: &str,
    min: usize,
    max: usize,
    cat: &Catalog,
) -> Result<usize, String> {
    let val =
        eval_integer_usize(raw).map_err(|_| cat.translate("dialogs.validation.invalidNumber"))?;
    if val < min || val > max {
        return Err(fmt_key(
            cat,
            "dialogs.validation.outOfRange",
            &[("min", &min.to_string()), ("max", &max.to_string())],
        ));
    }
    Ok(val)
}

pub(super) fn normalize_hex_or_auto(
    raw: &str,
    allow_auto_clear: bool,
    cat: &Catalog,
) -> Result<Option<String>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || (allow_auto_clear
            && (trimmed.eq_ignore_ascii_case("auto") || trimmed.eq_ignore_ascii_case("clear")))
    {
        return Ok(None);
    }
    if let Some((r, g, b)) = color_picker::parse_hex_rgb(trimmed) {
        Ok(Some(color_picker::rgb_to_hex(r, g, b)))
    } else {
        Err(cat.translate("colorPicker.invalidHex"))
    }
}

#[cfg(test)]
mod tests {
    use rocx_commands::{EditorSession, SessionConfig};
    use rocx_fonts::{DiscoveryMode, FontRegistry};
    use rocx_i18n::{Locale, catalog};
    use rocx_paint_ir::{DisplayCommand, PageDisplayList, Rgba8, kurbo};

    use crate::profile::ProfilePathsDesktopExt as _;
    use crate::state::ActiveDialog;

    use super::{
        DialogHost, confirm_dialog_commands, dialog_title_for_kind, fmt_key, format_num_trim,
        parse_bounded_f64, print_dialog,
    };

    #[test]
    fn all_dialog_titles_and_validation_messages_resolve_across_all_14_locales() {
        let kinds = [
            ActiveDialog::Font,
            ActiveDialog::Paragraph,
            ActiveDialog::Tabs,
            ActiveDialog::BordersAndShading,
            ActiveDialog::PageBorders,
            ActiveDialog::PageSetup,
            ActiveDialog::TableProperties,
            ActiveDialog::SplitCell,
            ActiveDialog::TableFormula,
            ActiveDialog::TableSort,
            ActiveDialog::ConvertTextTable {
                table_to_text: false,
            },
            ActiveDialog::ConvertTextTable {
                table_to_text: true,
            },
            ActiveDialog::ImageProperties,
            ActiveDialog::ImageCrop,
            ActiveDialog::ImageResize,
            ActiveDialog::ShapeResize,
            ActiveDialog::CompressImage,
            ActiveDialog::InsertShape,
            ActiveDialog::ShapeProperties,
            ActiveDialog::SmartArt,
            ActiveDialog::Hyperlink,
            ActiveDialog::Bookmark,
            ActiveDialog::Equation,
            ActiveDialog::Watermark,
            ActiveDialog::DropCap,
            ActiveDialog::LineNumbers,
            ActiveDialog::MultilevelList,
            ActiveDialog::Caption,
            ActiveDialog::TableOfFigures,
            ActiveDialog::CrossReference,
            ActiveDialog::MarkIndexEntry,
            ActiveDialog::MarkTocEntry,
            ActiveDialog::InsertIndex,
            ActiveDialog::ManageSources,
            ActiveDialog::InsertCitation,
            ActiveDialog::MasterDocument,
            ActiveDialog::MasterApplyTemplate,
            ActiveDialog::ConvertToMasterPrompt,
            ActiveDialog::ConvertToMasterDocument,
            ActiveDialog::MultiOpenPrompt,
            ActiveDialog::FindReplace { replace: true },
            ActiveDialog::WordCount,
            ActiveDialog::NewStyle,
            ActiveDialog::ModifyStyle,
            ActiveDialog::ManageStyles,
            ActiveDialog::TableStyle,
            ActiveDialog::Spelling,
            ActiveDialog::Language,
            ActiveDialog::Print,
            ActiveDialog::About,
            ActiveDialog::RecoveryPrompt,
            ActiveDialog::UnsavedChangesPrompt,
            ActiveDialog::CompareDocuments,
            ActiveDialog::SaveNamedVersion,
            ActiveDialog::ProtectDocument,
            ActiveDialog::Settings,
            ActiveDialog::InsertSymbol,
            ActiveDialog::GoTo,
            ActiveDialog::DocumentProperties,
            ActiveDialog::InsertTable,
            ActiveDialog::ImportNotices,
            ActiveDialog::FontViewer,
            ActiveDialog::MailMerge,
            ActiveDialog::Compliance,
            ActiveDialog::ComplianceCorrect,
            ActiveDialog::LanguagesOverview,
            ActiveDialog::UpdateCheck,
        ];
        for locale in Locale::ALL {
            let cat = catalog(locale);
            for kind in kinds {
                let title = dialog_title_for_kind(&kind, cat);
                assert!(
                    !title.is_empty() && !title.starts_with("??"),
                    "missing title for {kind:?} in {locale:?}"
                );
            }
            let err = parse_bounded_f64("9999", 1.0, 100.0, cat).expect_err("out of range");
            assert!(!err.starts_with("??"), "missing range error in {locale:?}");
            let msg = fmt_key(
                cat,
                "print.previewSheet",
                &[("current", "1"), ("total", "2")],
            );
            assert!(
                !msg.starts_with("??"),
                "missing print.previewSheet in {locale:?}"
            );

            let empty_cmp = super::compare_dialog::CompareDialogState::default();
            let orig_err = empty_cmp
                .build_command(cat)
                .expect_err("empty orig must fail");
            assert!(!orig_err.trim().is_empty() && !orig_err.starts_with("??"));

            let rev_cmp = super::compare_dialog::CompareDialogState {
                original_path: "orig.docx".to_owned(),
                ..super::compare_dialog::CompareDialogState::default()
            };
            let rev_err = rev_cmp.build_command(cat).expect_err("empty rev must fail");
            assert!(!rev_err.trim().is_empty() && !rev_err.starts_with("??"));

            let empty_ver = super::compare_dialog::SaveNamedVersionDialogState::default();
            let ver_err = empty_ver
                .build_command(cat)
                .expect_err("empty version label must fail");
            assert!(!ver_err.trim().is_empty() && !ver_err.starts_with("??"));
        }
        assert_eq!(format_num_trim(12.0), "12");
        assert_eq!(format_num_trim(12.50), "12.5");
    }

    #[test]
    fn all_dialog_catalog_keys_resolve_across_all_14_locales() {
        let dialog_keys = [
            "revisions.formattingDetails.fontFamily",
            "revisions.formattingDetails.fontSize",
            "table.borderWidths.halfPt",
            "table.borderWidths.onePt",
            "table.borderWidths.oneHalfPt",
            "table.borderWidths.twoPt",
            "table.borderWidths.threePt",
            "hyperlinkPopup.tooltip",
            "image.units",
            "image.unitCm",
            "dialogs.paragraph.unitPoints",
            "dialogs.paragraph.unitInches",
            "toolbar.insertTable",
            "tableDialog.columnWidths",
            "stylesDialog.rowBandSize",
            "stylesDialog.colBandSize",
            "tableStyleRegion.base",
            "tableStyleRegion.wholeTable",
            "tableStyleRegion.firstRow",
            "tableStyleRegion.lastRow",
            "tableStyleRegion.firstCol",
            "tableStyleRegion.band1Horz",
            "tableStyleRegion.band2Horz",
        ];
        for locale in Locale::ALL {
            let cat = catalog(locale);
            for key in dialog_keys {
                let text = cat.translate(key);
                assert!(
                    cat.get(key).is_some() && !text.starts_with("??"),
                    "missing i18n key `{key}` in locale {locale:?}: {text}"
                );
            }
            assert!(
                cat.get("styleInspector.fontFamily").is_none()
                    && cat.get("styleInspector.fontSize").is_none()
            );
        }

        let en = catalog(Locale::En);
        for key in super::super::version_pane::all_version_and_compare_i18n_keys() {
            let en_val = en.translate(key);
            assert!(
                en.get(key).is_some() && !en_val.starts_with("??") && !en_val.trim().is_empty(),
                "missing or empty en key `{key}`"
            );
            for locale in Locale::ALL {
                let cat = catalog(locale);
                let text = cat.translate(key);
                assert!(
                    cat.get(key).is_some() && !text.starts_with("??") && !text.trim().is_empty(),
                    "missing version/compare key `{key}` in locale {locale:?}: {text}"
                );
                if locale != Locale::En {
                    assert_ne!(
                        text, en_val,
                        "untranslated English stub for `{key}` in locale {locale:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn dialog_confirm_commands_cover_form_dialogs_and_reject_invalid_inputs() {
        let cat = catalog(Locale::En);
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut host = DialogHost::default();
        host.hyperlink.url = "https://example.org".to_owned();
        host.bookmark.name = "StartAnchor".to_owned();
        host.equation.source_text = "x^2".to_owned();
        host.new_style.style_id = "BodyNote".to_owned();
        host.new_style.name = "Body Note".to_owned();
        host.modify_style.style_id = "Normal".to_owned();
        host.modify_style.name = "Normal".to_owned();
        host.language.has_single_para_selection = true;
        host.save_named_version.label = "Milestone 1".to_owned();
        host.go_to.input_text = "1".to_owned();
        host.document_properties.title = "Quarterly Spec".to_owned();
        host.mark_index_entry.main_entry = "Term".to_owned();
        host.mark_toc_entry.entry_text = "Heading".to_owned();

        for kind in [
            ActiveDialog::Font,
            ActiveDialog::Paragraph,
            ActiveDialog::Tabs,
            ActiveDialog::BordersAndShading,
            ActiveDialog::PageBorders,
            ActiveDialog::PageSetup,
            ActiveDialog::TableProperties,
            ActiveDialog::InsertTable,
            ActiveDialog::SplitCell,
            ActiveDialog::TableFormula,
            ActiveDialog::TableSort,
            ActiveDialog::ConvertTextTable {
                table_to_text: false,
            },
            ActiveDialog::ConvertTextTable {
                table_to_text: true,
            },
            ActiveDialog::ImageProperties,
            ActiveDialog::ImageCrop,
            ActiveDialog::ImageResize,
            ActiveDialog::ShapeResize,
            ActiveDialog::CompressImage,
            ActiveDialog::InsertShape,
            ActiveDialog::ShapeProperties,
            ActiveDialog::SmartArt,
            ActiveDialog::Hyperlink,
            ActiveDialog::Bookmark,
            ActiveDialog::Equation,
            ActiveDialog::Watermark,
            ActiveDialog::DropCap,
            ActiveDialog::LineNumbers,
            ActiveDialog::MultilevelList,
            ActiveDialog::Caption,
            ActiveDialog::TableOfFigures,
            ActiveDialog::MarkIndexEntry,
            ActiveDialog::MarkTocEntry,
            ActiveDialog::InsertIndex,
            ActiveDialog::NewStyle,
            ActiveDialog::ModifyStyle,
            ActiveDialog::TableStyle,
            ActiveDialog::Language,
            ActiveDialog::SaveNamedVersion,
            ActiveDialog::ProtectDocument,
            ActiveDialog::Settings,
            ActiveDialog::InsertSymbol,
            ActiveDialog::GoTo,
            ActiveDialog::DocumentProperties,
        ] {
            let cmds = confirm_dialog_commands(&host, &session, kind, cat)
                .unwrap_or_else(|| panic!("expected form commands for {kind:?}"))
                .unwrap_or_else(|e| panic!("valid command failed for {kind:?}: {e}"));
            assert!(!cmds.is_empty());
        }

        // `!has_table` in TableProperties confirms `table.insert` (not `splitCell`).
        let ins_cmds = confirm_dialog_commands(&host, &session, ActiveDialog::TableProperties, cat)
            .expect("table insert cmds")
            .expect("valid insert");
        assert_eq!(ins_cmds[0].command.as_str(), "table.insert");

        // CrossReference rejects when no target is selected and emits command when a target exists.
        assert!(
            confirm_dialog_commands(&host, &session, ActiveDialog::CrossReference, cat)
                .expect("xref")
                .is_err()
        );
        host.cross_reference
            .targets
            .push(super::formatting_dialogs::CrossRefTargetItem {
                paragraph_id: Some(1),
                note_id: None,
                bookmark: Some("_Ref1".to_owned()),
                display: "Figure 1".to_owned(),
                page_number: Some("1".to_owned()),
            });
        host.cross_reference.selected_index = Some(0);
        let xref_cmds = confirm_dialog_commands(&host, &session, ActiveDialog::CrossReference, cat)
            .expect("xref cmds")
            .expect("valid xref");
        assert_eq!(xref_cmds[0].command.as_str(), "insert.crossReference");

        // Invalid Font input returns Err so `.on_ok` returns `false` and keeps dialog open.
        host.font.size_pt_text = "bad".to_owned();
        assert!(
            confirm_dialog_commands(&host, &session, ActiveDialog::Font, cat)
                .expect("font")
                .is_err()
        );

        for non_form in [
            ActiveDialog::FindReplace { replace: false },
            ActiveDialog::ManageStyles,
            ActiveDialog::Spelling,
            ActiveDialog::Compliance,
            ActiveDialog::ComplianceCorrect,
            ActiveDialog::LanguagesOverview,
            ActiveDialog::Print,
            ActiveDialog::RecoveryPrompt,
            ActiveDialog::CompareDocuments,
            ActiveDialog::MergeDocuments,
            ActiveDialog::PrivacyInspector,
            ActiveDialog::Redaction,
            ActiveDialog::WordCount,
            ActiveDialog::About,
            ActiveDialog::MarkdownSaveLossPrompt,
            ActiveDialog::OdtSaveLossPrompt,
            ActiveDialog::ExportLossPrompt,
            ActiveDialog::FontViewer,
            ActiveDialog::MailMerge,
            ActiveDialog::UpdateCheck,
        ] {
            assert!(confirm_dialog_commands(&host, &session, non_form, cat).is_none());
        }
        assert_eq!(
            dialog_title_for_kind(&ActiveDialog::OdtSaveLossPrompt, cat),
            cat.translate("odtSave.title")
        );
        assert_eq!(
            dialog_title_for_kind(&ActiveDialog::MergeDocuments, cat),
            cat.translate("dialogs.merge.title")
        );
        assert_eq!(
            dialog_title_for_kind(&ActiveDialog::PrivacyInspector, cat),
            cat.translate("dialogs.privacy.title")
        );
        assert_eq!(
            dialog_title_for_kind(&ActiveDialog::Redaction, cat),
            cat.translate("dialogs.redaction.title")
        );
        assert_eq!(
            dialog_title_for_kind(&ActiveDialog::ExportLossPrompt, cat),
            cat.translate("exportLoss.title")
        );
    }

    #[test]
    fn print_preview_generation_and_close_drop_stale_textures() {
        let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page");
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(24.0, 24.0, 120.0, 80.0),
            color: Rgba8::rgb(10, 20, 30),
        });
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let tex1 = print_dialog::rasterize_print_preview_sheet(&page, &fonts).expect("tex1");
        let tex2 = print_dialog::rasterize_print_preview_sheet(&page, &fonts).expect("tex2");
        let tex3 = print_dialog::rasterize_print_preview_sheet(&page, &fonts).expect("tex3");

        let mut host = DialogHost::default();
        host.print.preview_generation = 1;
        host.print.is_rendering_preview = true;

        // Matching Print + generation sets preview image.
        assert!(host.apply_print_preview_result(ActiveDialog::Print, 1, Some(tex1)));
        assert!(host.print.preview_image.is_some());
        assert!(!host.print.is_rendering_preview);

        // `release_print_preview` bumps generation and queues active texture for GPU drop.
        host.release_print_preview();
        assert_eq!(host.print.preview_generation, 2);
        assert!(host.print.preview_image.is_none());
        assert_eq!(host.take_pending_gpu_drops().len(), 1);

        // Stale completion for generation 1 is rejected and queued for GPU drop.
        assert!(!host.apply_print_preview_result(ActiveDialog::Print, 1, Some(tex2)));
        assert!(host.print.preview_image.is_none());
        assert_eq!(host.take_pending_gpu_drops().len(), 1);

        // Completion arriving while Print dialog is closed (`active_dialog != Print`) is dropped.
        assert!(!host.apply_print_preview_result(ActiveDialog::None, 2, Some(tex3)));
        assert!(host.print.preview_image.is_none());
        assert_eq!(host.take_pending_gpu_drops().len(), 1);

        // Reopening Print via `replace_print_state` releases prior image and advances generation.
        let tex4 = print_dialog::rasterize_print_preview_sheet(&page, &fonts).expect("tex4");
        assert!(host.apply_print_preview_result(ActiveDialog::Print, 2, Some(tex4)));
        let next = print_dialog::PrintDialogState::new(&[page], catalog(Locale::En));
        host.replace_print_state(next);
        assert!(host.print.preview_image.is_none());
        assert_eq!(host.print.preview_generation, 3);
        assert_eq!(host.take_pending_gpu_drops().len(), 1);
    }

    #[test]
    fn print_copies_edit_validates_without_rerasterizing_preview() {
        let mut page = PageDisplayList::new(0, 612.0, 792.0).expect("page");
        page.push(DisplayCommand::FillRect {
            rect: kurbo::Rect::new(24.0, 24.0, 120.0, 80.0),
            color: Rgba8::rgb(10, 20, 30),
        });
        let fonts = FontRegistry::new(DiscoveryMode::BundledOnly);
        let cat = catalog(Locale::En);
        let mut host = DialogHost::default();
        host.replace_print_state(print_dialog::PrintDialogState::new(&[page], cat));
        let gen_before = host.print.preview_generation;
        let tex = print_dialog::rasterize_print_preview_sheet(&host.print.imposed_pages[0], &fonts)
            .expect("tex");
        assert!(host.apply_print_preview_result(ActiveDialog::Print, gen_before, Some(tex)));

        assert!(!super::apply_print_text_edit(
            &mut host.print,
            "print.copies",
            "3".to_owned(),
            cat
        ));
        assert_eq!(host.print.preview_generation, gen_before);
        assert!(host.print.preview_image.is_some());
        assert!(host.print.validation_error.is_none());

        assert!(!super::apply_print_text_edit(
            &mut host.print,
            "print.copies",
            "0".to_owned(),
            cat
        ));
        assert_eq!(host.print.preview_generation, gen_before);
        assert!(host.print.preview_image.is_some());
        assert!(host.print.validation_error.is_some());

        assert!(super::apply_print_text_edit(
            &mut host.print,
            "print.range",
            "1".to_owned(),
            cat
        ));
    }

    #[test]
    fn compare_text_edit_clears_validation_error_and_status_message_across_all_fields() {
        let mut host = DialogHost::default();
        for (key, expected) in [
            ("compare.orig", "C:/docs/orig.docx"),
            ("compare.rev", "C:/docs/rev.docx"),
            ("compare.author", "Reviewer Two"),
        ] {
            host.compare.validation_error = Some("stale error".to_owned());
            host.compare.status_message = Some("The compared documents are identical.".to_owned());
            super::apply_compare_text_edit(&mut host.compare, key, expected.to_owned());
            assert!(
                host.compare.validation_error.is_none(),
                "{key} must clear validation_error"
            );
            assert!(
                host.compare.status_message.is_none(),
                "{key} must clear status_message"
            );
        }
        assert_eq!(host.compare.original_path, "C:/docs/orig.docx");
        assert_eq!(host.compare.revised_path, "C:/docs/rev.docx");
        assert_eq!(host.compare.author, "Reviewer Two");
    }

    #[test]
    fn bounded_measurement_parsers_and_blur_normalization_cover_all_fields() {
        use crate::measurement::LengthUnit;

        let cat = catalog(Locale::En);

        let pt = super::parse_bounded_length_pt("1 cm + 5 mm", LengthUnit::Cm, 0.0, 72.0, cat)
            .expect("valid length calc");
        assert!((pt - 15.0 * 72.0 / 25.4).abs() < 1e-6);
        let clamped = super::parse_bounded_length_pt("-0.005 pt", LengthUnit::Pt, 0.0, 72.0, cat)
            .expect("epsilon clamped");
        assert_eq!(clamped, 0.0);

        let err_cm = super::parse_bounded_length_pt("10 in", LengthUnit::Cm, 0.0, 72.0, cat)
            .expect_err("cm range error");
        assert!(err_cm.contains("cm"));
        let err_in = super::parse_bounded_length_pt("10 in", LengthUnit::In, 0.0, 72.0, cat)
            .expect_err("inch range error");
        assert!(err_in.contains("in"));
        assert!(super::parse_bounded_length_pt("1 / 0", LengthUnit::Pt, 0.0, 72.0, cat).is_err());

        let deg = super::parse_bounded_angle_deg("90° / 2", -360.0, 360.0, cat).expect("angle");
        assert_eq!(deg, 45.0);
        let err_deg = super::parse_bounded_angle_deg("400°", -360.0, 360.0, cat)
            .expect_err("angle out of range");
        assert!(err_deg.contains('°'));

        let pct = super::parse_bounded_percent("10% + 5%", 0.0, 99.0, cat).expect("percent");
        assert_eq!(pct, 15.0);
        let err_pct =
            super::parse_bounded_percent("150%", 0.0, 99.0, cat).expect_err("percent out of range");
        assert!(err_pct.contains('%'));

        assert_eq!(
            parse_bounded_f64("3 / 2", 0.5, 10.0, cat).expect("scalar"),
            1.5
        );
        assert!(parse_bounded_f64("1 / 0", 0.5, 10.0, cat).is_err());
        assert_eq!(
            super::parse_bounded_usize("2 + 1", 1, 10, cat).expect("usize"),
            3
        );
        assert!(super::parse_bounded_usize("foo", 1, 10, cat).is_err());
    }

    #[test]
    fn blur_normalization_updates_host_fields_and_paired_image_dimensions() {
        use crate::measurement::MeasurementSystem;

        let mut host = DialogHost::default();
        host.paragraph.measurement_system = MeasurementSystem::Metric;
        host.page_setup.measurement_system = MeasurementSystem::Metric;
        host.table_props.measurement_system = MeasurementSystem::Metric;
        host.tabs.measurement_system = MeasurementSystem::Metric;
        host.image.unit = super::formatting_dialogs::ImageDimensionUnit::Cm;
        host.image.lock_aspect_ratio = true;
        host.image.aspect_ratio = 2.0;

        host.font.size_pt_text = "10 pt + 8 px".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "font.size"),
            Some(("16 pt".to_owned(), None))
        );
        host.paragraph.left_indent_pt_text = "1 cm + 5 mm".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "para.left"),
            Some(("1.5 cm".to_owned(), None))
        );
        host.paragraph.space_before_pt_text = "10 mm - 2 pt".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "para.before"),
            Some(("26.35 pt".to_owned(), None))
        );
        host.paragraph.line_rule = "auto".to_owned();
        host.paragraph.line_value_text = "3 / 2".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "para.line"),
            Some(("1.5".to_owned(), None))
        );
        host.paragraph.line_rule = "exact".to_owned();
        host.paragraph.line_value_text = "12 pt + 4 px".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "para.line"),
            Some(("15 pt".to_owned(), None))
        );
        host.tabs.position_pt_text = "1 in".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "tabs.pos"),
            Some(("2.54 cm".to_owned(), None))
        );
        host.page_setup.width_in_text = "20 cm + 10 mm".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "page.width"),
            Some(("21 cm".to_owned(), None))
        );
        host.table_props.column_widths_pt_text = "1 in; 2.54 cm".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "table.col_widths"),
            Some(("2.54 cm, 2.54 cm".to_owned(), None))
        );
        host.image.width_pt_text = "10 cm".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "image.width"),
            Some((
                "10 cm".to_owned(),
                Some(("image.height", "5 cm".to_owned()))
            ))
        );
        host.image.height_pt_text = "3 cm".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "image.height"),
            Some(("3 cm".to_owned(), Some(("image.width", "6 cm".to_owned()))))
        );
        host.image.rotation_deg_text = "90° / 2".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "image.rot"),
            Some(("45°".to_owned(), None))
        );
        host.image.crop_left_pct_text = "10% + 5%".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "image.crop_l"),
            Some(("15%".to_owned(), None))
        );
        host.new_style.font_size_pt = "12 pt + 4 px".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "style.new_size"),
            Some(("15 pt".to_owned(), None))
        );
        host.modify_style.space_after_pt = "1 cm".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "style.mod_after"),
            Some(("28.35 pt".to_owned(), None))
        );

        host.font.size_pt_text = "1 / 0".to_owned();
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "font.size"),
            None
        );
        assert_eq!(
            super::normalize_host_field_on_blur(&mut host, "unknown.key"),
            None
        );
    }

    #[test]
    fn dialog_command_batch_invalidates_caches_on_partial_error_when_dirty() {
        use rocx_commands::CommandRequest;
        use rocx_contracts::CommandId;

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let cmds = vec![
            CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                serde_json::json!({ "text": "Partial" }),
            ),
            CommandRequest::new(
                CommandId::new("section.margins").unwrap(),
                serde_json::json!({ "leftTwips": 999_999 }),
            ),
        ];
        let mut invalidated = 0usize;
        let res = super::execute_dialog_command_batch(
            &cmds,
            |req| {
                session
                    .execute_command(req.clone())
                    .map(|out| out.changed)
                    .map_err(|e| e.to_string())
            },
            || invalidated += 1,
        );
        assert!(res.is_err(), "second command must fail");
        assert_eq!(
            invalidated, 1,
            "cache invalidation must still run when earlier command mutated session"
        );

        // If first command fails immediately with no mutation, invalidation must not run.
        let mut invalidated_clean = 0usize;
        let err_first = super::execute_dialog_command_batch(
            &cmds[1..],
            |req| {
                session
                    .execute_command(req.clone())
                    .map(|out| out.changed)
                    .map_err(|e| e.to_string())
            },
            || invalidated_clean += 1,
        );
        assert!(err_first.is_err());
        assert_eq!(invalidated_clean, 0);

        // Modal body max height clamps cleanly on short and tall viewports.
        assert_eq!(super::modal_body_max_height_px(900.0), 680.0);
        assert_eq!(super::modal_body_max_height_px(300.0), 160.0);
    }

    #[test]
    fn confirm_dialog_state_transition_clears_mounted_dialog_and_errors_without_dangling() {
        let root = std::env::temp_dir().join(format!("rocx-dlg-confirm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = crate::profile::ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().expect("init");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = crate::state::DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut host = DialogHost::default();

        // 1. Settings: failed validation leaves dialog open with error; valid confirm closes cleanly & clears error.
        state.chrome.active_dialog = ActiveDialog::Settings;
        host.mounted_dialog = ActiveDialog::Settings;
        host.settings = super::shell_dialogs::SettingsDialogState::from_state(&state);
        host.settings.ui_scale_pct_text = "999%".to_owned();
        assert!(!super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::Settings
        ));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::Settings);
        assert_eq!(host.mounted_dialog, ActiveDialog::Settings);
        assert!(host.settings.validation_error.is_some());

        host.settings.ui_scale_pct_text = "125%".to_owned();
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::Settings
        ));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert_eq!(host.mounted_dialog, ActiveDialog::None);
        assert!(host.settings.validation_error.is_none());
        assert!((state.session.ui_scale().factor() - 1.25).abs() < 0.01);

        // 2. InsertSymbol: confirm records recent symbol, clears mounted_dialog & errors.
        state.chrome.active_dialog = ActiveDialog::InsertSymbol;
        host.mounted_dialog = ActiveDialog::InsertSymbol;
        host.insert_symbol =
            super::shell_dialogs::InsertSymbolDialogState::from_settings(&state.settings);
        host.insert_symbol.selected_glyph = "Ω".to_owned();
        host.insert_symbol.validation_error = Some("stale".to_owned());
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::InsertSymbol
        ));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert_eq!(host.mounted_dialog, ActiveDialog::None);
        assert!(host.insert_symbol.validation_error.is_none());
        assert_eq!(
            state.settings.recent_symbols.first().map(String::as_str),
            Some("Ω")
        );

        // 3. GoTo: bad input keeps open with error; valid page closes cleanly and clears error.
        state.chrome.active_dialog = ActiveDialog::GoTo;
        host.mounted_dialog = ActiveDialog::GoTo;
        host.go_to = super::shell_dialogs::GoToDialogState::from_session(&state.session);
        host.go_to.input_text = "invalid".to_owned();
        assert!(!super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::GoTo
        ));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::GoTo);
        assert!(host.go_to.validation_error.is_some());

        host.go_to.input_text = "1".to_owned();
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::GoTo
        ));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert_eq!(host.mounted_dialog, ActiveDialog::None);
        assert!(host.go_to.validation_error.is_none());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn find_replace_dialog_host_sync_stepper_and_blur_work_for_all_inputs() {
        let mut host = DialogHost::default();
        super::apply_find_text_edit(&mut host.find_replace, "find.query", "alpha".to_owned());
        super::apply_find_text_edit(&mut host.find_replace, "find.replace", "beta".to_owned());
        super::apply_find_text_edit(
            &mut host.find_replace,
            "find.comment_author",
            "Alice".to_owned(),
        );
        super::apply_find_text_edit(&mut host.find_replace, "find.fmt_font", "Arial".to_owned());
        super::apply_find_text_edit(&mut host.find_replace, "find.fmt_size", "14".to_owned());
        super::apply_find_text_edit(
            &mut host.find_replace,
            "find.fmt_color",
            "#ff0000".to_owned(),
        );
        super::apply_find_text_edit(&mut host.find_replace, "find.rep_font", "Inter".to_owned());
        super::apply_find_text_edit(&mut host.find_replace, "find.rep_size", String::new());
        super::apply_find_text_edit(&mut host.find_replace, "find.rep_color", "auto".to_owned());

        assert_eq!(host.find_replace.find_text, "alpha");
        assert_eq!(host.find_replace.replace_text, "beta");
        assert_eq!(host.find_replace.comment_author, "Alice");
        assert_eq!(
            host.find_replace.find_format.font_family.as_deref(),
            Some("Arial")
        );
        assert_eq!(host.find_replace.find_format.font_size_pt, Some(14.0));
        assert_eq!(
            host.find_replace.find_format.color_hex.as_deref(),
            Some("FF0000")
        );
        assert_eq!(
            host.find_replace.replace_format.color_hex.as_deref(),
            Some("auto")
        );

        let (norm, paired) =
            super::normalize_host_field_on_blur(&mut host, "find.fmt_size").expect("norm size");
        assert_eq!(norm, "14 pt");
        assert!(paired.is_none());
        assert!(super::normalize_host_field_on_blur(&mut host, "find.rep_size").is_none());

        let (stepped, _) = super::steppers_previews::apply_step_to_dialog_host(
            &mut host,
            "find.fmt_size",
            None,
            super::steppers_previews::StepperValueKind::FontSizePt,
            1,
            crate::measurement::MeasurementSystem::Metric,
        )
        .expect("step fmt_size");
        assert_eq!(stepped, "15 pt");
        assert_eq!(host.find_replace.find_format.font_size_pt, Some(15.0));

        let (rep_stepped, _) = super::steppers_previews::apply_step_to_dialog_host(
            &mut host,
            "find.rep_size",
            Some(""),
            super::steppers_previews::StepperValueKind::FontSizePt,
            1,
            crate::measurement::MeasurementSystem::Metric,
        )
        .expect("step rep_size from empty");
        assert_eq!(rep_stepped, "12 pt");
        assert_eq!(host.find_replace.replace_format.font_size_pt, Some(12.0));
    }

    #[test]
    fn prepare_find_replace_state_on_open_clears_stale_matches_and_status_while_retaining_criteria()
    {
        use rocx_commands::CommandRequest;
        use rocx_contracts::{CommandId, FindMatchMode, FindScope};
        use serde_json::json;

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "alpha beta" }),
            ))
            .expect("insert text");

        let cat = catalog(Locale::En);
        let mut host = DialogHost::default();
        host.find_replace.find_text = "alpha".to_owned();
        host.find_replace.replace_text = "omega".to_owned();
        host.find_replace.set_match_mode(FindMatchMode::Regex);
        host.find_replace.set_scope(FindScope::DocumentAndComments);
        host.find_replace.comment_author = "Alice".to_owned();
        host.find_replace.find_format.bold = Some(true);
        host.find_replace.replace_format.italic = Some(true);
        host.find_replace.show_format_options = true;

        // Populate stale search hits, status, truncation, and error.
        host.find_replace.find_format.bold = None;
        assert_eq!(
            host.find_replace
                .execute_find(&mut session, cat)
                .expect("find"),
            1
        );
        host.find_replace.find_format.bold = Some(true);
        host.find_replace.truncated = true;
        host.find_replace.error_message = Some("old error".to_owned());
        assert!(!host.find_replace.matches.is_empty());
        assert_eq!(host.find_replace.current_index, Some(0));
        assert!(host.find_replace.status_message.is_some());

        // Reopening Find & Replace clears stale matches/index/truncated/status/error while retaining criteria.
        super::prepare_find_replace_state_on_open(&mut host, true, &session);
        assert!(host.find_replace.replace_mode);
        assert!(host.find_replace.matches.is_empty());
        assert_eq!(host.find_replace.current_index, None);
        assert!(!host.find_replace.truncated);
        assert_eq!(host.find_replace.status_message, None);
        assert_eq!(host.find_replace.error_message, None);

        assert_eq!(host.find_replace.find_text, "alpha");
        assert_eq!(host.find_replace.replace_text, "omega");
        assert_eq!(host.find_replace.match_mode, FindMatchMode::Regex);
        assert_eq!(host.find_replace.scope, FindScope::DocumentAndComments);
        assert_eq!(host.find_replace.comment_author, "Alice");
        assert_eq!(host.find_replace.find_format.bold, Some(true));
        assert_eq!(host.find_replace.replace_format.italic, Some(true));
        assert!(host.find_replace.show_format_options);
    }

    #[test]
    fn prepare_find_replace_state_on_open_preserves_state_when_returning_from_color_picker() {
        use rocx_commands::CommandRequest;
        use rocx_contracts::CommandId;
        use serde_json::json;

        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "alpha beta" }),
            ))
            .expect("insert text");

        let cat = catalog(Locale::En);
        let mut host = DialogHost::default();
        host.find_replace.find_text = "alpha".to_owned();
        host.find_replace.show_format_options = true;
        assert_eq!(
            host.find_replace
                .execute_find(&mut session, cat)
                .expect("find"),
            1
        );
        let expected_status = host.find_replace.status_message.clone();
        assert!(!host.find_replace.matches.is_empty());
        assert_eq!(host.find_replace.current_index, Some(0));

        host.pending_preserve_dialog = Some(ActiveDialog::FindReplace { replace: true });
        super::prepare_find_replace_state_on_open(&mut host, true, &session);

        assert!(host.pending_preserve_dialog.is_none());
        assert!(host.find_replace.replace_mode);
        assert!(host.find_replace.show_format_options);
        assert_eq!(host.find_replace.matches.len(), 1);
        assert_eq!(host.find_replace.current_index, Some(0));
        assert_eq!(host.find_replace.status_message, expected_status);
    }

    #[test]
    fn line_numbers_stepper_blur_and_live_preview_keys_align() {
        use super::steppers_previews::{StepperValueKind, apply_step_to_dialog_host};
        use crate::measurement::MeasurementSystem;

        let mut host = DialogHost::default();
        host.line_numbers.enabled = true;

        for key in ["ln.start", "ln.count_by", "ln.distance"] {
            assert!(
                super::key_triggers_live_preview(key),
                "expected `{key}` to trigger live preview"
            );
        }

        let (start_next, _) = apply_step_to_dialog_host(
            &mut host,
            "ln.start",
            None,
            StepperValueKind::Integer {
                step: 1,
                min: 1,
                max: 32_767,
            },
            2,
            MeasurementSystem::Metric,
        )
        .expect("step ln.start");
        assert_eq!(start_next, "3");
        assert_eq!(host.line_numbers.start_at_text, "3");

        let (count_next, _) = apply_step_to_dialog_host(
            &mut host,
            "ln.count_by",
            None,
            StepperValueKind::Integer {
                step: 1,
                min: 1,
                max: 100,
            },
            4,
            MeasurementSystem::Metric,
        )
        .expect("step ln.count_by");
        assert_eq!(count_next, "5");
        assert_eq!(host.line_numbers.count_by_text, "5");

        let (dist_next, _) = apply_step_to_dialog_host(
            &mut host,
            "ln.distance",
            Some("18 pt"),
            StepperValueKind::LengthInUnit {
                unit: super::LengthUnit::Pt,
                step_pt: 2.0,
                min_pt: 0.0,
                max_pt: 720.0,
            },
            1,
            MeasurementSystem::Metric,
        )
        .expect("step ln.distance");
        assert_eq!(dist_next, "20 pt");
        assert_eq!(host.line_numbers.from_text_pt_text, "20 pt");

        host.line_numbers.from_text_pt_text = "12".to_owned();
        let (norm, _) = super::normalize_host_field_on_blur(&mut host, "ln.distance")
            .expect("blur ln.distance");
        assert_eq!(norm, "12 pt");
    }

    #[test]
    fn table_sort_and_convert_dialog_transitions_validate_and_close_cleanly() {
        use rocx_commands::DocumentSelection;
        use rocx_layout::CaretPosition;
        use rocx_store::{StoryScope, TransactionOptions, TreeDocOp};

        let root = std::env::temp_dir().join(format!("rocx-dlg-tblsort-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = crate::profile::ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().expect("init");
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let part_id = session.package().main_part_id().clone();
        let p0 = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Name\tScore".to_owned(),
                    },
                    TreeDocOp::SplitParagraph {
                        paragraph_id: p0,
                        offset: "Name\tScore".len(),
                        tail_style_id: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("seed p0");
        let p1 = session.store().body().index().paragraphs()[1];
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: p1,
                        offset: 0,
                        text: "Zebra\t10".to_owned(),
                    },
                    TreeDocOp::SplitParagraph {
                        paragraph_id: p1,
                        offset: "Zebra\t10".len(),
                        tail_style_id: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .expect("seed p1");
        let p2 = session.store().body().index().paragraphs()[2];
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p2,
                    offset: 0,
                    text: "Alpha\t20".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("seed p2");
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: p2,
                        utf16_offset: 8,
                    },
                )
                .expect("selection"),
            )
            .expect("set selection");

        let mut state = crate::state::DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut host = DialogHost::default();

        // Titles and live-preview keys across all 14 locales.
        for loc in Locale::ALL {
            let cat = catalog(loc);
            for dlg in [
                ActiveDialog::TableSort,
                ActiveDialog::ConvertTextTable {
                    table_to_text: false,
                },
                ActiveDialog::ConvertTextTable {
                    table_to_text: true,
                },
            ] {
                let title = super::dialog_title_for_kind(&dlg, cat);
                assert!(!title.is_empty() && !title.starts_with("??"), "{title}");
            }
        }
        assert!(super::key_triggers_live_preview("table.convert_cols"));
        assert!(super::key_triggers_live_preview("table.convert_custom_sep"));

        // 1. Convert Text -> Table: bad column count keeps modal open with validation_error.
        let dlg_text_to_tbl = ActiveDialog::ConvertTextTable {
            table_to_text: false,
        };
        state.chrome.active_dialog = dlg_text_to_tbl;
        host.mounted_dialog = dlg_text_to_tbl;
        host.convert_text_table =
            super::formatting_dialogs::ConvertTextTableDialogState::from_session(
                &state.session,
                false,
            );
        host.convert_text_table.column_count_text = "99".to_owned();
        assert!(!super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            dlg_text_to_tbl
        ));
        assert_eq!(state.chrome.active_dialog, dlg_text_to_tbl);
        assert!(host.convert_text_table.validation_error.is_some());

        host.convert_text_table.column_count_text = "2".to_owned();
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            dlg_text_to_tbl
        ));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert_eq!(host.mounted_dialog, ActiveDialog::None);
        assert!(host.convert_text_table.validation_error.is_none());
        assert_eq!(state.session.store().body().index().tables().len(), 1);

        // 2. Table Sort: confirms, sorts rows, and clears mounted_dialog + errors.
        state.chrome.active_dialog = ActiveDialog::TableSort;
        host.mounted_dialog = ActiveDialog::TableSort;
        host.table_sort =
            super::formatting_dialogs::TableSortDialogState::from_session(&state.session);
        host.table_sort.has_header_row = true;
        host.table_sort.validation_error = Some("stale".to_owned());
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::TableSort
        ));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert_eq!(host.mounted_dialog, ActiveDialog::None);
        assert!(host.table_sort.validation_error.is_none());

        // 3. Convert Table -> Text: confirms and removes table cleanly.
        let dlg_tbl_to_text = ActiveDialog::ConvertTextTable {
            table_to_text: true,
        };
        state.chrome.active_dialog = dlg_tbl_to_text;
        host.mounted_dialog = dlg_tbl_to_text;
        host.convert_text_table =
            super::formatting_dialogs::ConvertTextTableDialogState::from_session(
                &state.session,
                true,
            );
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            dlg_tbl_to_text
        ));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert!(state.session.store().body().index().tables().is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn insert_barcode_dialog_transitions_validate_step_and_drop_gpu_cleanly() {
        let root = std::env::temp_dir().join(format!("rocx-dlg-barcode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let profile = crate::profile::ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().expect("init");
        let session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        let mut state = crate::state::DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut host = DialogHost::default();

        for loc in Locale::ALL {
            let cat = catalog(loc);
            let title = super::dialog_title_for_kind(&ActiveDialog::InsertBarcode, cat);
            assert!(!title.is_empty() && !title.starts_with("??"), "{title}");
        }
        state.chrome.active_dialog = ActiveDialog::InsertBarcode;
        host.mounted_dialog = ActiveDialog::InsertBarcode;
        host.barcode = super::formatting_dialogs::BarcodeDialogState::from_session_with_system(
            &state.session,
            crate::measurement::MeasurementSystem::Imperial,
        );
        host.barcode.refresh_preview_image(
            state.session.fonts(),
            false,
            220,
            200,
            catalog(Locale::En),
            &mut host.pending_gpu_drops,
        );
        assert!(host.barcode.preview_image.is_some());
        host.release_barcode_preview();
        assert!(host.barcode.preview_image.is_none());
        assert_eq!(host.take_pending_gpu_drops().len(), 1);

        let kind = super::steppers_previews::StepperValueKind::LengthPt {
            step_pt: 7.2,
            min_pt: 18.0,
            max_pt: 720.0,
        };
        let (next_w, _) = super::steppers_previews::apply_step_to_dialog_host(
            &mut host,
            "barcode.width",
            None,
            kind,
            1,
            crate::measurement::MeasurementSystem::Imperial,
        )
        .expect("step barcode.width");
        assert_eq!(host.barcode.width_pt_text, next_w);
        let (next_h, _) = super::steppers_previews::apply_step_to_dialog_host(
            &mut host,
            "barcode.height",
            None,
            kind,
            -1,
            crate::measurement::MeasurementSystem::Imperial,
        )
        .expect("step barcode.height");
        assert_eq!(host.barcode.height_pt_text, next_h);

        host.barcode.payload = String::new();
        assert!(!super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::InsertBarcode
        ));
        assert!(host.barcode.validation_error.is_some());
        assert_eq!(state.chrome.active_dialog, ActiveDialog::InsertBarcode);

        host.barcode.payload = "HELLO".to_owned();
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::InsertBarcode
        ));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert!(host.barcode.validation_error.is_none());
        assert!(rocx_commands::selected_drawing_is_barcode(&state.session));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn insert_media_ole_dialog_validates_sandbox_confirms_and_surfaces_errors() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-media-ole-dlg-test-{nanos}"));
        let profile = crate::profile::ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().unwrap();
        let session =
            rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default())
                .unwrap();
        let mut state = crate::state::DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut host = super::DialogHost::default();
        for loc in rocx_i18n::Locale::ALL {
            let title = super::dialog_title_for_kind(
                &ActiveDialog::InsertMediaOle,
                rocx_i18n::catalog(loc),
            );
            assert!(!title.is_empty() && !title.starts_with("??"), "{title}");
        }
        state.chrome.active_dialog = ActiveDialog::InsertMediaOle;
        host.mounted_dialog = ActiveDialog::InsertMediaOle;
        host.media_ole = super::formatting_dialogs::MediaOleDialogState::from_session(
            &state.session,
            super::formatting_dialogs::MediaOleTab::Online,
        );
        host.media_ole.online_url = "javascript:alert(1)".to_owned();
        assert!(!super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::InsertMediaOle
        ));
        assert!(host.media_ole.validation_error.is_some());
        assert_eq!(state.chrome.active_dialog, ActiveDialog::InsertMediaOle);

        host.media_ole.online_url = "https://media.example.org/demo".to_owned();
        host.media_ole.display_label = "Demo Stream".to_owned();
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::InsertMediaOle
        ));
        assert_eq!(state.chrome.active_dialog, ActiveDialog::None);
        assert!(host.media_ole.validation_error.is_none());
        assert!(rocx_commands::selected_drawing_is_media_or_ole(
            &state.session
        ));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn content_control_dialog_cc_inputs_trigger_live_preview_and_refresh_state() {
        for key in [
            "cc.sample",
            "cc.val_min",
            "cc.val_max",
            "cc.val_pattern",
            "cc.val_message",
            "cc.date_format",
            "cc.item_display",
            "cc.item_value",
        ] {
            assert!(
                super::key_triggers_live_preview(key),
                "`{key}` must trigger live dialog preview refresh"
            );
        }
        let mut st = super::formatting_dialogs::ContentControlDialogState {
            validation_kind: super::formatting_dialogs::ContentControlValidationKind::Regex,
            ..Default::default()
        };
        super::apply_content_control_input(&mut st, "cc.val_pattern", "^[0-9]+$".to_owned());
        super::apply_content_control_input(&mut st, "cc.sample", "abc".to_owned());
        assert!(st.live_validation_error().is_some());
        super::apply_content_control_input(&mut st, "cc.sample", "42".to_owned());
        assert!(st.live_validation_error().is_none());
    }

    #[test]
    fn issue2_single_line_input_metrics_leave_headroom_for_descenders() {
        let (std_h_rem, std_py_px, std_lh) = super::dialog_single_line_input_metrics(false);
        let (sm_h_rem, sm_py_px, sm_lh) = super::dialog_single_line_input_metrics(true);
        let std_px_x = super::dialog_single_line_input_padding_x_px(false);
        let sm_px_x = super::dialog_single_line_input_padding_x_px(true);
        assert!(std_h_rem >= 1.8 && std_py_px <= 2.0 && std_px_x <= 5.0 && std_lh >= 1.35);
        assert!(sm_h_rem >= 1.6 && sm_py_px <= 1.0 && sm_px_x <= 4.0 && sm_lh >= 1.3);
    }

    #[test]
    fn dialog_f1_help_and_shortcut_bypass_work_for_all_dialogs() {
        use gpui_kit::{Keystroke, Modifiers};
        use rocx_i18n::Locale;

        assert!(super::is_bare_f1_keystroke(
            &Keystroke::parse("f1").expect("f1")
        ));
        assert!(!super::is_bare_f1_keystroke(&Keystroke {
            key: "f1".into(),
            key_char: None,
            modifiers: Modifiers {
                shift: true,
                ..Default::default()
            },
        }));
        assert!(super::should_bypass_dialog_shortcuts(
            ActiveDialog::Settings,
            true
        ));
        assert!(!super::should_bypass_dialog_shortcuts(
            ActiveDialog::Settings,
            false
        ));
        assert!(!super::should_bypass_dialog_shortcuts(
            ActiveDialog::About,
            true
        ));
        for dlg in [
            ActiveDialog::About,
            ActiveDialog::GoTo,
            ActiveDialog::FindReplace { replace: false },
            ActiveDialog::PasteSpecial,
            ActiveDialog::InsertTable,
            ActiveDialog::ColorPicker,
            ActiveDialog::FontViewer,
            ActiveDialog::MailMerge,
            ActiveDialog::Compliance,
            ActiveDialog::ComplianceCorrect,
            ActiveDialog::LanguagesOverview,
        ] {
            assert!(
                crate::ui::help::dialog_help_url(dlg, Locale::En).is_some(),
                "expected help URL for {dlg:?}"
            );
        }
    }

    #[test]
    fn issue5_and_issue7_doc_properties_and_settings_widths_prevent_overlap() {
        assert!(super::dialog_width_for_kind(&ActiveDialog::DocumentProperties) >= 640.0);
        assert!(super::dialog_width_for_kind(&ActiveDialog::Settings) >= 760.0);
    }

    #[test]
    fn issue8_tabbed_dialogs_pin_fixed_panel_heights() {
        for dlg in [
            ActiveDialog::Settings,
            ActiveDialog::Paragraph,
            ActiveDialog::Tabs,
            ActiveDialog::TableProperties,
            ActiveDialog::Font,
            ActiveDialog::ImageProperties,
            ActiveDialog::ImageCrop,
            ActiveDialog::ImageResize,
            ActiveDialog::ShapeResize,
            ActiveDialog::InsertMediaOle,
            ActiveDialog::FindReplace { replace: false },
            ActiveDialog::FindReplace { replace: true },
            ActiveDialog::InsertBarcode,
            ActiveDialog::InsertSymbol,
            ActiveDialog::GoTo,
            ActiveDialog::Watermark,
        ] {
            let h = super::tabbed_dialog_panel_height_px(dlg);
            assert!(
                matches!(h, Some(v) if v >= 200.0),
                "{dlg:?} must pin a fixed tab panel height"
            );
            let panel_h = h.unwrap();
            let win_h = super::dialog_default_height_for_kind(&dlg);
            assert!(
                win_h >= panel_h + super::tabbed_dialog_chrome_height_px(dlg),
                "{dlg:?} window height ({win_h}) must fit largest panel ({panel_h}) plus chrome"
            );
        }
        assert_eq!(
            super::tabbed_dialog_panel_height_px(ActiveDialog::FindReplace { replace: false }),
            super::tabbed_dialog_panel_height_px(ActiveDialog::FindReplace { replace: true })
        );
        assert_eq!(
            super::tabbed_dialog_panel_height_px(ActiveDialog::ImageProperties),
            super::tabbed_dialog_panel_height_px(ActiveDialog::ImageCrop)
        );
        assert_eq!(
            super::tabbed_dialog_panel_height_px(ActiveDialog::About),
            None
        );
    }

    #[test]
    fn dialog_resizability_defaults_to_false_with_explicit_exceptions() {
        let all_dialogs = [
            ActiveDialog::Font,
            ActiveDialog::Paragraph,
            ActiveDialog::Tabs,
            ActiveDialog::BordersAndShading,
            ActiveDialog::PageSetup,
            ActiveDialog::TableProperties,
            ActiveDialog::SplitCell,
            ActiveDialog::ImageProperties,
            ActiveDialog::ImageCrop,
            ActiveDialog::ImageResize,
            ActiveDialog::Hyperlink,
            ActiveDialog::Bookmark,
            ActiveDialog::Equation,
            ActiveDialog::Watermark,
            ActiveDialog::FindReplace { replace: false },
            ActiveDialog::FindReplace { replace: true },
            ActiveDialog::WordCount,
            ActiveDialog::NewStyle,
            ActiveDialog::ModifyStyle,
            ActiveDialog::ManageStyles,
            ActiveDialog::TableStyle,
            ActiveDialog::Spelling,
            ActiveDialog::Language,
            ActiveDialog::Print,
            ActiveDialog::About,
            ActiveDialog::RecoveryPrompt,
            ActiveDialog::UnsavedChangesPrompt,
            ActiveDialog::CompareDocuments,
            ActiveDialog::SaveNamedVersion,
            ActiveDialog::MarkdownSaveLossPrompt,
            ActiveDialog::OdtSaveLossPrompt,
            ActiveDialog::PasteSpecial,
            ActiveDialog::PageBorders,
            ActiveDialog::ProtectDocument,
            ActiveDialog::Settings,
            ActiveDialog::InsertSymbol,
            ActiveDialog::GoTo,
            ActiveDialog::DocumentProperties,
            ActiveDialog::InsertTable,
            ActiveDialog::DropCap,
            ActiveDialog::LineNumbers,
            ActiveDialog::TableFormula,
            ActiveDialog::TableSort,
            ActiveDialog::ConvertTextTable {
                table_to_text: false,
            },
            ActiveDialog::MultilevelList,
            ActiveDialog::Caption,
            ActiveDialog::TableOfFigures,
            ActiveDialog::CrossReference,
            ActiveDialog::MarkIndexEntry,
            ActiveDialog::InsertIndex,
            ActiveDialog::ManageSources,
            ActiveDialog::InsertCitation,
            ActiveDialog::MasterDocument,
            ActiveDialog::MasterApplyTemplate,
            ActiveDialog::ConvertToMasterPrompt,
            ActiveDialog::ConvertToMasterDocument,
            ActiveDialog::MultiOpenPrompt,
            ActiveDialog::MarkTocEntry,
            ActiveDialog::CompressImage,
            ActiveDialog::InsertShape,
            ActiveDialog::ShapeProperties,
            ActiveDialog::ShapeResize,
            ActiveDialog::SmartArt,
            ActiveDialog::InsertBarcode,
            ActiveDialog::InsertMediaOle,
            ActiveDialog::ContentControl,
            ActiveDialog::Thesaurus,
            ActiveDialog::Hyphenation,
            ActiveDialog::MergeDocuments,
            ActiveDialog::PrivacyInspector,
            ActiveDialog::Redaction,
            ActiveDialog::ExportLossPrompt,
            ActiveDialog::ColorPicker,
            ActiveDialog::BatchExport,
            ActiveDialog::ImportNotices,
            ActiveDialog::FontViewer,
            ActiveDialog::MailMerge,
            ActiveDialog::Compliance,
            ActiveDialog::ComplianceCorrect,
            ActiveDialog::LanguagesOverview,
            ActiveDialog::UpdateCheck,
        ];
        for dlg in all_dialogs {
            let expected = matches!(dlg, ActiveDialog::Print | ActiveDialog::ImportNotices);
            assert_eq!(
                super::dialog_is_resizable(&dlg),
                expected,
                "unexpected resizability for {dlg:?}"
            );
            let h = super::dialog_default_height_for_kind(&dlg);
            assert!(
                (220.0..=720.0).contains(&h),
                "{dlg:?} height ({h}) must be within non-clipping dialog bounds"
            );
        }
    }

    #[test]
    fn issue11_batch_export_slot_routes_to_dialog_and_validates_state() {
        assert_eq!(
            crate::chrome_router::dialog_for_slot("file.exportMulti"),
            Some(ActiveDialog::BatchExport)
        );
        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        assert!(super::dialog_width_for_kind(&ActiveDialog::BatchExport) >= 540.0);
        let title = super::dialog_title_for_kind(&ActiveDialog::BatchExport, cat);
        assert!(!title.is_empty() && !title.starts_with("??"));

        let mut st = super::shell_dialogs::BatchExportDialogState::default();
        assert!(st.is_selected("pdf"));
        st.clear_all();
        assert!(st.validate(cat).is_err());
        st.select_all();
        st.output_dir = String::new();
        assert!(st.validate(cat).is_err());

        let tmp = std::env::temp_dir().join(format!(
            "rocx-issue11-dlg-state-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&tmp).unwrap();
        st.output_dir = tmp.to_string_lossy().into_owned();
        let (dir, fmts) = st.validate(cat).expect("valid batch export state");
        assert_eq!(dir, tmp);
        assert_eq!(fmts.len(), crate::native_io::BATCH_EXPORT_FORMATS.len());
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn issue9_qat_customizable_slots_all_resolve_icons() {
        for slot_id in rocx_commands::QAT_CUSTOMIZABLE_SLOTS {
            let icon = crate::ui::slot_widgets::slot_icon(slot_id);
            assert!(
                !matches!(icon, gpui_kit::assets::IconName::SlidersHorizontal),
                "QAT slot `{slot_id}` fell back to generic SlidersHorizontal icon"
            );
        }
    }

    #[test]
    fn issue13_paste_special_use_as_default_persists_when_checked() {
        let legacy: crate::profile::DesktopSettings =
            serde_json::from_str("{}").expect("legacy settings deserialize");
        assert_eq!(
            legacy.default_paste_mode,
            crate::profile::DefaultPasteMode::KeepSourceFormatting
        );

        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-issue13-paste-def-{nanos}"));
        let profile = crate::profile::ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().unwrap();
        let mut session =
            rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default())
                .unwrap();
        session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.insertText").unwrap(),
                serde_json::json!({ "text": "Hello" }),
            ))
            .unwrap();
        session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.selectAll").unwrap(),
                serde_json::json!({}),
            ))
            .unwrap();
        session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.copy").unwrap(),
                serde_json::json!({}),
            ))
            .unwrap();

        let mut state = crate::state::DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut host = super::DialogHost::default();
        state.chrome.active_dialog = ActiveDialog::PasteSpecial;
        host.mounted_dialog = ActiveDialog::PasteSpecial;
        host.paste_special = super::formatting_dialogs::PasteSpecialDialogState {
            mode: super::formatting_dialogs::PasteSpecialMode::PlainText,
            use_as_default: false,
            validation_error: None,
        };
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::PasteSpecial
        ));
        assert_eq!(
            state.settings.default_paste_mode,
            crate::profile::DefaultPasteMode::KeepSourceFormatting
        );

        state.chrome.active_dialog = ActiveDialog::PasteSpecial;
        host.mounted_dialog = ActiveDialog::PasteSpecial;
        host.paste_special = super::formatting_dialogs::PasteSpecialDialogState {
            mode: super::formatting_dialogs::PasteSpecialMode::MergeFormatting,
            use_as_default: true,
            validation_error: None,
        };
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::PasteSpecial
        ));
        assert_eq!(
            state.settings.default_paste_mode,
            crate::profile::DefaultPasteMode::MergeFormatting
        );
        let reloaded = profile.ensure_initialized().expect("reload settings");
        assert_eq!(
            reloaded.default_paste_mode,
            crate::profile::DefaultPasteMode::MergeFormatting
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn paste_special_preselects_mode_and_checks_use_as_default_when_previously_saved() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-paste-special-preselect-{nanos}"));
        let profile = crate::profile::ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().unwrap();
        let mut session =
            rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default())
                .unwrap();
        session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.insertText").unwrap(),
                serde_json::json!({ "text": "Hello" }),
            ))
            .unwrap();
        session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.selectAll").unwrap(),
                serde_json::json!({}),
            ))
            .unwrap();
        session
            .execute_command(rocx_commands::CommandRequest::new(
                rocx_contracts::CommandId::new("edit.copy").unwrap(),
                serde_json::json!({}),
            ))
            .unwrap();

        let mut state = crate::state::DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut host = super::DialogHost::default();

        // 1. Fresh settings: defaults to KeepSource and use_as_default = false.
        super::prepare_paste_special_state_on_open(&mut host, &state.settings);
        assert_eq!(
            host.paste_special.mode,
            super::formatting_dialogs::PasteSpecialMode::KeepSource
        );
        assert!(!host.paste_special.use_as_default);

        // 2. User picks PlainText without checking use_as_default and confirms.
        state.chrome.active_dialog = ActiveDialog::PasteSpecial;
        host.mounted_dialog = ActiveDialog::PasteSpecial;
        host.paste_special.mode = super::formatting_dialogs::PasteSpecialMode::PlainText;
        host.paste_special.use_as_default = false;
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::PasteSpecial
        ));
        assert_eq!(
            state.settings.last_paste_special_mode,
            Some(crate::profile::DefaultPasteMode::KeepTextOnly)
        );
        assert!(!state.settings.has_custom_default_paste_mode);
        assert_eq!(
            state.settings.default_paste_mode,
            crate::profile::DefaultPasteMode::KeepSourceFormatting
        );

        let reloaded = profile
            .ensure_initialized()
            .expect("reload after non-default");
        assert_eq!(
            reloaded.last_paste_special_mode,
            Some(crate::profile::DefaultPasteMode::KeepTextOnly)
        );
        assert!(!reloaded.has_custom_default_paste_mode);
        super::prepare_paste_special_state_on_open(&mut host, &reloaded);
        assert_eq!(
            host.paste_special.mode,
            super::formatting_dialogs::PasteSpecialMode::PlainText
        );
        assert!(!host.paste_special.use_as_default);

        // 3. User picks MergeFormatting with use_as_default checked and confirms.
        state.chrome.active_dialog = ActiveDialog::PasteSpecial;
        host.mounted_dialog = ActiveDialog::PasteSpecial;
        host.paste_special.mode = super::formatting_dialogs::PasteSpecialMode::MergeFormatting;
        host.paste_special.use_as_default = true;
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::PasteSpecial
        ));
        let reloaded = profile.ensure_initialized().expect("reload after default");
        assert_eq!(
            reloaded.default_paste_mode,
            crate::profile::DefaultPasteMode::MergeFormatting
        );
        assert_eq!(
            reloaded.last_paste_special_mode,
            Some(crate::profile::DefaultPasteMode::MergeFormatting)
        );
        assert!(reloaded.has_custom_default_paste_mode);

        super::prepare_paste_special_state_on_open(&mut host, &reloaded);
        assert_eq!(
            host.paste_special.mode,
            super::formatting_dialogs::PasteSpecialMode::MergeFormatting
        );
        assert!(host.paste_special.use_as_default);

        // 4. User unchecks use_as_default and confirms KeepSource -> clears has_custom_default_paste_mode
        //    and remembers KeepSource while preserving MergeFormatting as default_paste_mode.
        state.chrome.active_dialog = ActiveDialog::PasteSpecial;
        host.mounted_dialog = ActiveDialog::PasteSpecial;
        host.paste_special.mode = super::formatting_dialogs::PasteSpecialMode::KeepSource;
        host.paste_special.use_as_default = false;
        assert!(super::confirm_dialog_state_transition(
            &mut state,
            &mut host,
            ActiveDialog::PasteSpecial
        ));
        let reloaded = profile.ensure_initialized().expect("reload after uncheck");
        assert_eq!(
            reloaded.default_paste_mode,
            crate::profile::DefaultPasteMode::MergeFormatting
        );
        assert_eq!(
            reloaded.last_paste_special_mode,
            Some(crate::profile::DefaultPasteMode::KeepSourceFormatting)
        );
        assert!(!reloaded.has_custom_default_paste_mode);

        super::prepare_paste_special_state_on_open(&mut host, &reloaded);
        assert_eq!(
            host.paste_special.mode,
            super::formatting_dialogs::PasteSpecialMode::KeepSource
        );
        assert!(!host.paste_special.use_as_default);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dialog_persistence_keys_and_width_budgets_cover_chrome_and_scrollbar_gutter() {
        let mut keys = std::collections::BTreeSet::new();
        let all_dialogs = [
            ActiveDialog::Font,
            ActiveDialog::Paragraph,
            ActiveDialog::Tabs,
            ActiveDialog::BordersAndShading,
            ActiveDialog::PageSetup,
            ActiveDialog::TableProperties,
            ActiveDialog::SplitCell,
            ActiveDialog::ImageProperties,
            ActiveDialog::ImageCrop,
            ActiveDialog::ImageResize,
            ActiveDialog::Hyperlink,
            ActiveDialog::Bookmark,
            ActiveDialog::Equation,
            ActiveDialog::Watermark,
            ActiveDialog::FindReplace { replace: false },
            ActiveDialog::WordCount,
            ActiveDialog::NewStyle,
            ActiveDialog::ModifyStyle,
            ActiveDialog::ManageStyles,
            ActiveDialog::TableStyle,
            ActiveDialog::Spelling,
            ActiveDialog::Language,
            ActiveDialog::Print,
            ActiveDialog::About,
            ActiveDialog::RecoveryPrompt,
            ActiveDialog::UnsavedChangesPrompt,
            ActiveDialog::CompareDocuments,
            ActiveDialog::SaveNamedVersion,
            ActiveDialog::MarkdownSaveLossPrompt,
            ActiveDialog::OdtSaveLossPrompt,
            ActiveDialog::PasteSpecial,
            ActiveDialog::PageBorders,
            ActiveDialog::ProtectDocument,
            ActiveDialog::Settings,
            ActiveDialog::InsertSymbol,
            ActiveDialog::GoTo,
            ActiveDialog::DocumentProperties,
            ActiveDialog::InsertTable,
            ActiveDialog::DropCap,
            ActiveDialog::LineNumbers,
            ActiveDialog::TableFormula,
            ActiveDialog::TableSort,
            ActiveDialog::ConvertTextTable {
                table_to_text: false,
            },
            ActiveDialog::MultilevelList,
            ActiveDialog::Caption,
            ActiveDialog::TableOfFigures,
            ActiveDialog::CrossReference,
            ActiveDialog::MarkIndexEntry,
            ActiveDialog::InsertIndex,
            ActiveDialog::ManageSources,
            ActiveDialog::InsertCitation,
            ActiveDialog::MasterDocument,
            ActiveDialog::MasterApplyTemplate,
            ActiveDialog::ConvertToMasterPrompt,
            ActiveDialog::ConvertToMasterDocument,
            ActiveDialog::MultiOpenPrompt,
            ActiveDialog::MarkTocEntry,
            ActiveDialog::CompressImage,
            ActiveDialog::InsertShape,
            ActiveDialog::ShapeProperties,
            ActiveDialog::ShapeResize,
            ActiveDialog::SmartArt,
            ActiveDialog::InsertBarcode,
            ActiveDialog::InsertMediaOle,
            ActiveDialog::ContentControl,
            ActiveDialog::Thesaurus,
            ActiveDialog::Hyphenation,
            ActiveDialog::MergeDocuments,
            ActiveDialog::PrivacyInspector,
            ActiveDialog::Redaction,
            ActiveDialog::ExportLossPrompt,
            ActiveDialog::ColorPicker,
            ActiveDialog::BatchExport,
            ActiveDialog::ImportNotices,
            ActiveDialog::FontViewer,
            ActiveDialog::MailMerge,
            ActiveDialog::Compliance,
            ActiveDialog::ComplianceCorrect,
            ActiveDialog::LanguagesOverview,
            ActiveDialog::UpdateCheck,
        ];
        for dlg in all_dialogs {
            let key = super::dialog_persistence_key(&dlg);
            assert!(
                !key.is_empty() && key != "none" && keys.insert(key),
                "duplicate or invalid persistence key `{key}` for {dlg:?}"
            );
            let w = super::dialog_width_for_kind(&dlg);
            assert!(
                w >= 500.0,
                "{dlg:?} width ({w}) must fit controls + 40px padding + {}px scrollbar gutter",
                super::DIALOG_SCROLLBAR_GUTTER_PX
            );
        }
    }

    #[test]
    fn normalize_hex_or_auto_accepts_hash_prefixed_and_shorthand_hex() {
        let cat = catalog(Locale::En);
        assert_eq!(
            super::normalize_hex_or_auto("#ff00aa", true, cat).unwrap(),
            Some("FF00AA".to_owned())
        );
        assert_eq!(
            super::normalize_hex_or_auto("#f0a", true, cat).unwrap(),
            Some("FF00AA".to_owned())
        );
        assert_eq!(
            super::normalize_hex_or_auto("auto", true, cat).unwrap(),
            None
        );
        assert!(super::normalize_hex_or_auto("#12", false, cat).is_err());
    }

    #[test]
    fn confirm_insert_shape_records_recent_shape_template() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-recent-shape-{nanos}"));
        let profile = crate::profile::ProfilePaths::from_root(&root);
        let settings = profile.ensure_initialized().unwrap();
        let session =
            rocx_commands::EditorSession::new_blank(rocx_commands::SessionConfig::default())
                .unwrap();
        let mut state = crate::state::DocumentWindowState::from_startup(
            session,
            profile.clone(),
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        let mut host = super::DialogHost::default();
        host.insert_shape.template_id = "line_arrow".to_owned();
        super::apply_confirmed_dialog_state_core(&mut state, &mut host, ActiveDialog::InsertShape);
        assert_eq!(state.settings.recent_shapes, vec!["line_arrow".to_owned()]);
        let reloaded = profile.ensure_initialized().expect("reload settings");
        assert_eq!(reloaded.recent_shapes, vec!["line_arrow".to_owned()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn dialog_host_deferred_mount_tracks_generation_and_deduplicates_syncs() {
        let mut host = super::DialogHost::default();
        assert!(!host.should_mount_dialog(ActiveDialog::None));
        assert!(host.should_mount_dialog(ActiveDialog::Paragraph));

        let gen1 = host.begin_dialog_mount(ActiveDialog::Paragraph);
        assert!(
            !host.should_mount_dialog(ActiveDialog::Paragraph),
            "repeated sync while Paragraph mount is pending must be deduplicated"
        );
        assert!(host.is_pending_mount_current(ActiveDialog::Paragraph, gen1));
        assert!(host.should_mount_dialog(ActiveDialog::PageSetup));

        let gen2 = host.begin_dialog_mount(ActiveDialog::PageSetup);
        assert_ne!(gen1, gen2);
        assert!(!host.is_pending_mount_current(ActiveDialog::Paragraph, gen1));
        assert!(!host.fail_dialog_mount(ActiveDialog::Paragraph, gen1));
        assert!(host.is_pending_mount_current(ActiveDialog::PageSetup, gen2));

        host.mounted_dialog = ActiveDialog::PageSetup;
        assert!(host.fail_dialog_mount(ActiveDialog::PageSetup, gen2));
        assert_eq!(host.mounted_dialog, ActiveDialog::None);
        assert_eq!(host.pending_dialog_mount, None);

        let gen3 = host.begin_dialog_mount(ActiveDialog::Font);
        host.cancel_pending_dialog_mount();
        assert!(!host.is_pending_mount_current(ActiveDialog::Font, gen3));
        assert!(host.should_mount_dialog(ActiveDialog::Font));
    }

    #[test]
    fn dialog_alignment_icons_match_toolbar_slot_icons() {
        use gpui_kit::assets::IconName;

        use crate::ui::slot_widgets::slot_icon;

        assert_eq!(
            super::horizontal_align_icon("left"),
            slot_icon("paragraph.alignLeft")
        );
        assert_eq!(
            super::horizontal_align_icon("center"),
            slot_icon("paragraph.alignCenter")
        );
        assert_eq!(
            super::horizontal_align_icon("right"),
            slot_icon("paragraph.alignRight")
        );
        assert_eq!(
            super::horizontal_align_icon("both"),
            slot_icon("paragraph.alignJustify")
        );
        assert_eq!(super::horizontal_align_icon("decimal"), IconName::Hash);
        assert_eq!(
            super::horizontal_align_icon("bar"),
            IconName::SeparatorVertical
        );

        assert_eq!(
            super::vertical_align_icon("top"),
            IconName::AlignVerticalJustifyStart
        );
        assert_eq!(
            super::vertical_align_icon("center"),
            slot_icon("table.cellAlign")
        );
        assert_eq!(
            super::vertical_align_icon("middle"),
            slot_icon("table.cellAlign")
        );
        assert_eq!(
            super::vertical_align_icon("bottom"),
            IconName::AlignVerticalJustifyEnd
        );
        assert_eq!(
            super::vertical_align_icon("both"),
            IconName::AlignVerticalSpaceBetween
        );
        assert_eq!(
            super::vertical_align_icon("justify"),
            IconName::AlignVerticalSpaceBetween
        );
    }

    #[test]
    fn color_picker_window_uses_two_column_dimensions_and_is_non_resizable() {
        assert_eq!(
            super::dialog_width_for_kind(&ActiveDialog::ColorPicker),
            super::color_picker::COLOR_PICKER_DIALOG_WIDTH_PX
        );
        assert_eq!(
            super::dialog_default_height_for_kind(&ActiveDialog::ColorPicker),
            super::color_picker::COLOR_PICKER_DIALOG_HEIGHT_PX
        );
        assert!(!super::dialog_is_resizable(&ActiveDialog::ColorPicker));
    }

    #[test]
    fn audit_fit_dialog_widths_and_heights_cover_controls_without_clipping() {
        for (kind, min_height) in [
            (ActiveDialog::ContentControl, 720.0),
            (ActiveDialog::PageSetup, 720.0),
            (ActiveDialog::Equation, 720.0),
            (ActiveDialog::MultilevelList, 700.0),
            (ActiveDialog::InsertTable, 600.0),
            (ActiveDialog::CompressImage, 620.0),
            (ActiveDialog::LineNumbers, 575.0),
            (ActiveDialog::BordersAndShading, 500.0),
            (ActiveDialog::InsertCitation, 490.0),
            (ActiveDialog::About, 370.0),
        ] {
            assert!(super::dialog_default_height_for_kind(&kind) >= min_height);
        }

        for (kind, min_width) in [
            (ActiveDialog::ManageSources, 920.0),
            (ActiveDialog::Paragraph, 800.0),
            (ActiveDialog::TableProperties, 800.0),
            (ActiveDialog::PageSetup, 710.0),
            (ActiveDialog::Hyphenation, 700.0),
            (ActiveDialog::Thesaurus, 680.0),
            (ActiveDialog::ImageProperties, 680.0),
            (ActiveDialog::CompressImage, 640.0),
            (ActiveDialog::InsertTable, 630.0),
            (ActiveDialog::DropCap, 630.0),
            (ActiveDialog::LineNumbers, 630.0),
            (ActiveDialog::MarkTocEntry, 630.0),
        ] {
            assert!(super::dialog_width_for_kind(&kind) >= min_width);
        }

        assert!(
            super::tabbed_dialog_chrome_height_px(ActiveDialog::InsertMediaOle) >= 220.0,
            "InsertMediaOle must budget chrome height for bottom security notice"
        );
        assert!(super::tabbed_dialog_panel_height_px(ActiveDialog::Settings) >= Some(590.0));
        assert!(super::tabbed_dialog_panel_height_px(ActiveDialog::TableProperties) >= Some(510.0));
    }

    #[test]
    fn dropdown_selector_selected_option_label_handles_match_fallback_and_empty() {
        let empty: Vec<(u8, String)> = Vec::new();
        assert_eq!(super::selected_option_label(&empty, &1), "");

        let opts = vec![
            (1u8, "Alpha".to_owned()),
            (2u8, "Beta".to_owned()),
            (3u8, "Gamma".to_owned()),
        ];
        assert_eq!(super::selected_option_label(&opts, &2), "Beta");
        assert_eq!(super::selected_option_label(&opts, &99), "Alpha");
    }

    #[test]
    fn dropdown_selector_index_label_handles_in_bounds_out_of_bounds_and_empty() {
        let empty: Vec<String> = Vec::new();
        assert_eq!(super::selected_option_label_by_index(&empty, Some(0)), "");
        assert_eq!(super::selected_option_label_by_index(&empty, None), "");

        let labels = vec!["First".to_owned(), "Second".to_owned(), "Third".to_owned()];
        assert_eq!(
            super::selected_option_label_by_index(&labels, Some(1)),
            "Second"
        );
        assert_eq!(
            super::selected_option_label_by_index(&labels, Some(99)),
            "First"
        );
        assert_eq!(
            super::selected_option_label_by_index(&labels, None),
            "First"
        );
    }

    #[test]
    fn dropdown_selector_scroll_cap_and_gutter_activate_above_eight_items() {
        assert_eq!(super::dropdown_scroll_max_height(0), None);
        assert_eq!(super::dropdown_scroll_max_height(8), None);
        assert_eq!(
            super::dropdown_scroll_max_height(9),
            Some(super::DROPDOWN_MAX_HEIGHT_PX)
        );
        assert_eq!(super::dropdown_item_right_padding(8), 0.0);
        assert_eq!(
            super::dropdown_item_right_padding(9),
            super::DROPDOWN_SCROLLBAR_GUTTER_PX
        );
        const {
            assert!(super::DROPDOWN_SCROLLBAR_GUTTER_PX >= 16.0);
        }
    }

    #[test]
    fn radio_selector_disabled_flags_preserve_per_item_state_and_pad_short_slices() {
        assert_eq!(
            super::resolve_disabled_flags(3, &[false, true]),
            vec![false, true, false]
        );
        assert_eq!(
            super::resolve_disabled_flags(2, &[true, false, true]),
            vec![true, false]
        );
        assert_eq!(
            super::resolve_disabled_flags(3, &[]),
            vec![false, false, false]
        );
    }

    #[test]
    fn radio_selector_narrow_pane_stacks_above_two_options() {
        assert!(super::radio_horizontal_for_narrow_pane(0));
        assert!(super::radio_horizontal_for_narrow_pane(2));
        assert!(!super::radio_horizontal_for_narrow_pane(3));
        assert!(!super::radio_horizontal_for_narrow_pane(4));
    }
}
