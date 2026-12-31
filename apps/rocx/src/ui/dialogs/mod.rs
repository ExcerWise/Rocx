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
pub mod library_rename_dialog;
pub mod mail_merge_dialog;
pub mod master_template_dialog;
pub mod mnemonics;
pub mod multi_open_dialog;
pub mod onboarding_dialog;
pub mod print_dialog;
pub mod privacy_dialogs;
pub mod proofing_templates;
pub mod protect_dialog;
pub mod rename_workspace_dialog;
pub mod shell_dialogs;
pub mod steppers_previews;
pub mod style_dialogs;
pub mod style_format_editors;
pub mod update_dialog;
pub mod zotero_dialogs;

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

/// Independent host slot backing an [`edition_action_dialog::EditionActionDialogState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditionActionSlot {
    Modal,
    Modeless,
}

/// Persistent dialog state + input entity registry held across renders on [`AppWorkspaceView`].
#[derive(Default)]
pub(crate) struct DialogHost {
    pub(crate) discard_candidate: Option<crate::recovery_bridge::PendingRecoveryDraft>,
    pub(crate) safe_action_focus: Option<FocusHandle>,
    pub(crate) recovery_error: Option<String>,
    pub(crate) mounted_dialog: ActiveDialog,
    pub(crate) pending_dialog_mount: Option<ActiveDialog>,
    pub(crate) dialog_mount_generation: u64,
    pub(crate) dialog_window_handle: Option<AnyWindowHandle>,
    pub(crate) modeless_edition_window_handle: Option<AnyWindowHandle>,
    pub(crate) modeless_edition_pending_mount: bool,
    pub(crate) modeless_edition_mount_generation: u64,
    pub(crate) restore_modeless_edition_on_modal_close: bool,
    pub(crate) workspace_window_handle: Option<AnyWindowHandle>,
    pub(crate) workspace_window_bounds: Option<Bounds<gpui_kit::Pixels>>,
    pub(crate) inputs: BTreeMap<&'static str, Entity<InputState>>,
    pub(crate) date_pickers:
        BTreeMap<String, Entity<gpui_kit::component::date_picker::DatePickerState>>,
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
    pub(crate) suppress_workspace_reactivation_on_close: bool,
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
    pub(crate) modeless_edition_action: edition_action_dialog::EditionActionDialogState,
    pub(crate) edition_thumbnail_scroll: gpui_kit::UniformListScrollHandle,
    pub(crate) modeless_edition_thumbnail_scroll: gpui_kit::UniformListScrollHandle,
    pub(crate) library_rename: library_rename_dialog::LibraryRenameDialogState,
    pub(crate) rename_workspace: rename_workspace_dialog::RenameWorkspaceDialogState,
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
    pub(crate) zotero: crate::zotero_bridge::ZoteroUiState,
}

impl DialogHost {
    fn focus_safe_action(&mut self, window: &mut Window, cx: &mut Context<AppWorkspaceView>) {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        self.safe_action_focus = Some(focus);
        cx.notify();
    }
    pub(crate) fn should_mount_dialog(&self, target: ActiveDialog) -> bool {
        if target == ActiveDialog::None || self.pending_dialog_mount == Some(target) {
            return false;
        }
        target != self.mounted_dialog || self.dialog_window_handle.is_none()
    }

    pub(crate) fn begin_dialog_mount(&mut self, dialog: ActiveDialog) -> u64 {
        self.dialog_mount_generation = self.dialog_mount_generation.wrapping_add(1);
        self.pending_dialog_mount = Some(dialog);
        self.suppress_workspace_reactivation_on_close = false;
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

    /// Arms a one-shot flag suppressing parent workspace reactivation when the currently open
    /// dialog closes (e.g., because the dialog just opened a new foreground SDI window).
    pub(crate) fn suppress_workspace_reactivation_if_dialog_open(&mut self) -> bool {
        if self.mounted_dialog != ActiveDialog::None || self.dialog_window_handle.is_some() {
            self.suppress_workspace_reactivation_on_close = true;
            true
        } else {
            false
        }
    }

    /// Consumes and returns whether parent workspace reactivation should be skipped on dialog close.
    pub(crate) fn take_suppress_workspace_reactivation(&mut self) -> bool {
        std::mem::take(&mut self.suppress_workspace_reactivation_on_close)
    }

    pub(crate) fn edition_action_state(
        &self,
        slot: EditionActionSlot,
    ) -> &edition_action_dialog::EditionActionDialogState {
        match slot {
            EditionActionSlot::Modal => &self.edition_action,
            EditionActionSlot::Modeless => &self.modeless_edition_action,
        }
    }

    pub(crate) fn edition_action_state_mut(
        &mut self,
        slot: EditionActionSlot,
    ) -> &mut edition_action_dialog::EditionActionDialogState {
        match slot {
            EditionActionSlot::Modal => &mut self.edition_action,
            EditionActionSlot::Modeless => &mut self.modeless_edition_action,
        }
    }

    pub(crate) fn edition_thumbnail_scroll(
        &self,
        slot: EditionActionSlot,
    ) -> &gpui_kit::UniformListScrollHandle {
        match slot {
            EditionActionSlot::Modal => &self.edition_thumbnail_scroll,
            EditionActionSlot::Modeless => &self.modeless_edition_thumbnail_scroll,
        }
    }

    pub(crate) fn should_mount_modeless_edition(&self) -> bool {
        !self.modeless_edition_pending_mount && self.modeless_edition_window_handle.is_none()
    }

    pub(crate) fn begin_modeless_edition_mount(&mut self) -> u64 {
        self.modeless_edition_mount_generation =
            self.modeless_edition_mount_generation.wrapping_add(1);
        self.modeless_edition_pending_mount = true;
        self.modeless_edition_mount_generation
    }

    pub(crate) fn cancel_pending_modeless_edition_mount(&mut self) {
        self.modeless_edition_pending_mount = false;
        self.modeless_edition_mount_generation =
            self.modeless_edition_mount_generation.wrapping_add(1);
    }

    pub(crate) fn is_pending_modeless_edition_mount_current(&self, generation: u64) -> bool {
        self.modeless_edition_pending_mount && self.modeless_edition_mount_generation == generation
    }

    pub(crate) fn finish_modeless_edition_mount(
        &mut self,
        generation: u64,
        handle: AnyWindowHandle,
    ) -> bool {
        if !self.is_pending_modeless_edition_mount_current(generation) {
            return false;
        }
        self.modeless_edition_pending_mount = false;
        self.modeless_edition_window_handle = Some(handle);
        true
    }

    pub(crate) fn fail_modeless_edition_mount(&mut self, generation: u64) -> bool {
        if !self.is_pending_modeless_edition_mount_current(generation) {
            return false;
        }
        self.modeless_edition_pending_mount = false;
        true
    }

    pub(crate) fn mark_restore_modeless_edition_on_modal_close(&mut self) {
        self.restore_modeless_edition_on_modal_close =
            self.modeless_edition_window_handle.is_some() || self.modeless_edition_pending_mount;
    }

    pub(crate) fn clear_restore_modeless_edition_on_modal_close(&mut self) {
        self.restore_modeless_edition_on_modal_close = false;
    }

    pub(crate) fn take_restore_modeless_edition_on_modal_close(&mut self) -> bool {
        std::mem::replace(&mut self.restore_modeless_edition_on_modal_close, false)
    }

    pub(crate) fn input_text(&self, key: &'static str, cx: &App) -> String {
        self.inputs
            .get(key)
            .map(|e| e.read(cx).value().to_string())
            .unwrap_or_default()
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

    pub(crate) fn has_pending_gpu_drops(&self) -> bool {
        !self.pending_gpu_drops.is_empty()
            || self.edition_action.has_retired_thumbnails()
            || self.modeless_edition_action.has_retired_thumbnails()
    }

    pub(crate) fn take_pending_gpu_drops(&mut self) -> Vec<Arc<RenderImage>> {
        self.edition_action
            .drain_thumbnails(&mut self.pending_gpu_drops);
        self.modeless_edition_action
            .drain_thumbnails(&mut self.pending_gpu_drops);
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

mod dialog;
use self::dialog::{
    MODELESS_EDITION_PERSISTENCE_KEY, capture_dialog_placement_from_window,
    capture_modeless_edition_placement_from_window, close_modeless_edition_dialog,
    collect_display_work_areas, dialog_default_height_for_kind, ensure_dialog_input,
    focus_after_modal_dialog_close, is_bare_f1_keystroke, open_deferred_dialog_window,
    open_deferred_modeless_edition_window, resolve_dialog_window_title,
    should_bypass_dialog_shortcuts,
};
pub(crate) use self::dialog::{
    dialog_close_returns_to_workspace_root, dialog_is_resizable, dialog_persistence_key,
    persist_and_close_all_dialog_windows, persist_and_close_dialog_window,
};
pub(super) use self::dialog::{run_on_workspace_window, sync_input_pair};

mod prepare_dialog_state;
use self::prepare_dialog_state::prepare_dialog_state_and_inputs;

mod prepare_formatting_dialog;
use self::prepare_formatting_dialog::{
    apply_content_control_input, prepare_formatting_and_insert_dialog,
};

mod prepare;
use self::prepare::{
    apply_barcode_text_edit, apply_equation_text_edit, apply_smartart_label_edit,
    prepare_image_inputs, prepare_proofing_dialog, prepare_style_dialog,
    sync_manage_sources_inputs_pair,
};

mod sync_input_dialog;
#[cfg(test)]
use self::sync_input_dialog::key_triggers_live_preview;
use self::sync_input_dialog::sync_input_to_dialog_state;

mod dialog_content_footer;
pub use self::dialog_content_footer::dialog_title_for_kind;
#[cfg(test)]
use self::dialog_content_footer::execute_dialog_command_batch;
#[cfg(test)]
pub(crate) use self::dialog_content_footer::prepare_find_replace_state_on_open;
pub(crate) use self::dialog_content_footer::{
    apply_compare_text_edit, apply_merge_text_edit, apply_print_text_edit,
    prepare_paste_special_state_on_open,
};
pub(super) use self::dialog_content_footer::{
    apply_dialog_commands, close_active_modal, scrollable_dialog_body, scrollable_tab_panel,
    tabbed_dialog_chrome_height_px, tabbed_dialog_panel_height_px,
};
use self::dialog_content_footer::{
    apply_find_text_edit, build_dialog_content_and_footer, cancel_pending_prompt_state_for_dialog,
    cleanup_closed_dialog, dialog_width_for_kind, prepare_find_replace_dialog,
};

mod confirm_non_form_dialog;
#[cfg(test)]
use self::confirm_non_form_dialog::apply_confirmed_dialog_state_core;
use self::confirm_non_form_dialog::confirm_active_dialog;
#[cfg(test)]
pub(crate) use self::confirm_non_form_dialog::confirm_dialog_commands;
pub(super) use self::confirm_non_form_dialog::{
    apply_and_close_dialog, confirm_and_close_dialog, notify_workspace_document_mutated,
    open_templates_import_picker,
};
#[cfg(test)]
use self::confirm_non_form_dialog::{clear_dialog_validation_error, set_dialog_error_on_host};

mod dropdown_menu_label;
pub(crate) use self::dropdown_menu_label::{
    configure_dialog_single_line_input, dialog_input_height, dropdown_item_right_padding,
    dropdown_presets_with_custom, dropdown_scroll_max_height, input_adjacent_button,
};

#[cfg(test)]
pub(super) use self::dropdown_menu_label::{
    DIALOG_INPUT_HEIGHT_REM, dialog_single_line_input_metrics,
    dialog_single_line_input_padding_x_px, resolve_disabled_flags, selected_option_label,
    selected_option_label_by_index,
};
pub(super) use self::dropdown_menu_label::{
    dialog_footer_close_only, dialog_footer_ok_cancel, error_banner, form_grid_pair, form_row,
    horizontal_align_icon, icon_only_option_pill, info_banner, input_control,
    input_control_disabled, input_control_full_width, input_control_full_width_disabled,
    option_pill, option_pill_with_icon, option_pill_with_icon_and_mnemonic,
    option_pill_with_mnemonic, radio_horizontal_for_narrow_pane, render_checkbox_line,
    render_checkbox_line_disabled, render_dropdown_index_selector, render_dropdown_menu_with_label,
    render_dropdown_selector, render_dropdown_selector_disabled, render_radio_selector,
    render_radio_selector_with_disabled, render_radio_selector_with_icons, section_heading,
    vertical_align_icon,
};

mod normalize;
use self::normalize::normalize_dialog_input_on_blur;
#[cfg(test)]
pub(crate) use self::normalize::normalize_host_field_on_blur;
pub(super) use self::normalize::{
    cmd_req, fmt_key, normalize_hex_or_auto, parse_bounded_angle_deg, parse_bounded_f64,
    parse_bounded_length_pt, parse_bounded_percent, parse_bounded_usize,
};

mod dialog_window;
use self::dialog_window::DialogWindowView;

mod workspace_dialogs;
#[cfg(test)]
use self::workspace_dialogs::modal_body_max_height_px;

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
                state
                    .chrome
                    .set_status_banner(crate::state::StatusBannerKind::Error, banner_err);
            }
            false
        }
    }
}

/// Threshold above which dropdown popup menus cap height and enable vertical scrolling.
pub(super) const DROPDOWN_SCROLL_THRESHOLD: usize = 8;
/// Maximum popup menu height when scrolling is enabled.
pub(super) const DROPDOWN_MAX_HEIGHT_PX: f32 = 280.0;
/// Right gutter reserved on scrollable dropdown items so the vertical scrollbar never overlays text.
pub(super) const DROPDOWN_SCROLLBAR_GUTTER_PX: f32 = 16.0;

// --- Blur Normalization & Parsing/Formatting Utilities ---

struct BlurSyncOutcome {
    normalized: String,
    paired: Option<(&'static str, String)>,
}

#[cfg(test)]
mod tests;

#[cfg(all(test, not(target_os = "macos")))]
pub(super) use tests::headless::verify_dialog_builders_in_app;
