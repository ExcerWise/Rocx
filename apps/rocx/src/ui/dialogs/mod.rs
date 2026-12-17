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

mod dialog;
use self::dialog::{
    capture_dialog_placement_from_window, collect_display_work_areas,
    dialog_default_height_for_kind, ensure_dialog_input, focus_workspace_canvas_deferred,
    is_bare_f1_keystroke, open_deferred_dialog_window, resolve_dialog_window_title,
    should_bypass_dialog_shortcuts,
};
pub(crate) use self::dialog::{
    dialog_is_resizable, dialog_persistence_key, persist_and_close_dialog_window,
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
pub(crate) use self::dropdown_menu_label::dropdown_presets_with_custom;

pub(super) use self::dropdown_menu_label::{
    configure_dialog_single_line_input, dialog_footer_close_only, dialog_footer_ok_cancel,
    error_banner, form_grid_pair, form_row, horizontal_align_icon, icon_only_option_pill,
    info_banner, input_control, input_control_disabled, input_control_full_width,
    input_control_full_width_disabled, option_pill, option_pill_with_icon,
    option_pill_with_icon_and_mnemonic, option_pill_with_mnemonic,
    radio_horizontal_for_narrow_pane, render_checkbox_line, render_checkbox_line_disabled,
    render_dropdown_index_selector, render_dropdown_selector, render_dropdown_selector_disabled,
    render_radio_selector, render_radio_selector_with_disabled, render_radio_selector_with_icons,
    section_heading, vertical_align_icon,
};
#[cfg(test)]
pub(super) use self::dropdown_menu_label::{
    dialog_single_line_input_metrics, dialog_single_line_input_padding_x_px,
    dropdown_item_right_padding, dropdown_scroll_max_height, resolve_disabled_flags,
    selected_option_label, selected_option_label_by_index,
};

mod normalize;
use self::normalize::normalize_dialog_input_on_blur;
#[cfg(test)]
pub(crate) use self::normalize::normalize_host_field_on_blur;
pub(super) use self::normalize::{
    cmd_req, fmt_key, normalize_hex_or_auto, parse_bounded_angle_deg, parse_bounded_f64,
    parse_bounded_length_pt, parse_bounded_percent, parse_bounded_usize,
};

struct DialogWindowView {
    workspace: Entity<AppWorkspaceView>,
    dialog: ActiveDialog,
    focus_handle: FocusHandle,
    show_mnemonics: bool,
    last_recorded_origin: Option<(f32, f32)>,
    _workspace_obs: Subscription,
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

#[cfg(test)]
fn modal_body_max_height_px(viewport_height_px: f32) -> f32 {
    (viewport_height_px - 220.0).max(160.0)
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
