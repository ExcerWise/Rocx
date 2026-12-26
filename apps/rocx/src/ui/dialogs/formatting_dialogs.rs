//! Formatting, Page Setup, Table, Image, Hyperlink, Bookmark, Equation, and Watermark dialogs.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::radio::{Radio, RadioGroup};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::tab::{Tab, TabBar};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Icon, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, Context, FontWeight, Hsla, InteractiveElement as _, IntoElement as _,
    ParentElement as _, PathBuilder, Pixels, SharedString, StatefulInteractiveElement as _,
    Styled as _, WeakEntity, Window, canvas, div, fill, point, px, size,
};
use rocx_commands::{
    CommandRequest, EditorSession, ImageCompressPlanOptions, ImageCompressPreview,
    preview_image_compression,
};
use rocx_contracts::{
    BarcodeSymbology, CitationStyle, CommandId, DropCapMode, DropCapSpec, FontVariationCoord,
    FormValidationRule, ImageCompressionFormat, ImageCompressionPreset, LineNumberRestart,
    MAX_VARIATION_AXES, NodeId, OpenTypeLigatures, OpenTypeNumForm, OpenTypeNumSpacing,
    ParagraphComposerMode, QrErrorCorrection, ShapePresetKind, ShapeStrokeDash,
    ShapeTemplateCategory, ShapeTemplateEntry, TableSortDirection, TableSortType,
    TextTableSeparator, shape_template_catalog,
};
use rocx_fonts::{FontCapabilities, VariableAxisInfo};
use rocx_i18n::{Catalog, Locale};
use rocx_layout::{
    BookmarkPageLocation, CollectedIndexEntry, IndexSpec, LineSpacingRule, ParagraphAlignment,
    TabStopAlignment, TabStopLeader, UnderlineStyle, VerticalAlign,
    build_alphabetical_index_entries, format_index_paragraphs,
};
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    BarcodeSpec, BibAuthor, BibSource, BibSourceType, ContentControlKind, ContentControlListItem,
    ContentControlLock, DEFAULT_BARCODE_HEIGHT_EMU, DEFAULT_BARCODE_WIDTH_EMU,
    DEFAULT_LINEAR_BARCODE_HEIGHT_EMU, DEFAULT_LINEAR_BARCODE_WIDTH_EMU, DocumentProtectionEdit,
    EmbeddedObjectKind, EmbeddedObjectSummary, MasterSubDocEntry, MultilevelListLevelSpec,
    MultilevelListSpec, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PAPER_FORMATS,
    PaperFormatSpec, REL_TYPE_HYPERLINK, ShapeVerticalAnchor, StoryScope, StyleKind, XmlNamespace,
    default_page_size_twips_for_lang, default_paper_format_id_for_lang, detect_paper_format_id,
    ec_level_id_str, format_bibliography_entry, format_inline_citation,
    list_document_content_controls, list_embedded_objects, list_master_subdocs,
    list_numbering_definitions, list_styles, normalize_hex_rgb, paper_format_by_id,
    read_barcode_spec, read_bibliography_from_package, read_default_tab_stop_twips,
    read_document_protection, read_drawing_decorative, read_drop_cap_spec, read_paragraph_composer,
    read_section_line_numbering, read_shape_summary, read_tracking_settings, render_barcode_svg,
    sanitize_online_media_url, settings_part_id, symbology_id_str, validate_form_field_value,
};
use serde_json::{Value, json};

use crate::measurement::{
    LengthUnit, MeasurementSystem, eval_length_pt, format_angle_deg, format_length, format_percent,
    split_measurement_list,
};
use crate::native_io::FileDialogKind;
use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::canvas_interaction::{SafeClickLink, resolve_safe_click_link};
use crate::ui::slot_widgets::{
    collect_package_font_names, lucide_15_icon, shading_color_swatches, text_color_swatches,
};
use crate::ui::status_bar::{find_wml_child, resolve_caret_formatting, story_part_ref};

use super::color_picker::{ColorPickerTarget, render_dialog_color_selector};

use super::steppers_previews::{
    NumericStepperConfig, StepperValueKind, default_length_step_pt, image_unit_step_pt,
    render_borders_live_preview, render_drop_cap_live_preview, render_font_live_preview,
    render_line_numbers_live_preview, render_multilevel_list_live_preview, render_numeric_stepper,
    render_page_borders_live_preview, render_page_setup_live_preview,
    render_paragraph_live_preview,
};
use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, apply_and_close_dialog, apply_dialog_commands, close_active_modal,
    cmd_req, dialog_footer_ok_cancel, error_banner, fmt_key, form_grid_pair, form_row,
    format_num_trim, horizontal_align_icon, icon_only_option_pill, info_banner, input_control,
    input_control_disabled, input_control_full_width, input_control_full_width_disabled,
    normalize_hex_or_auto, option_pill, option_pill_with_icon, parse_bounded_angle_deg,
    parse_bounded_f64, parse_bounded_length_pt, parse_bounded_percent, parse_bounded_usize,
    render_checkbox_line, render_checkbox_line_disabled, render_dropdown_index_selector,
    render_dropdown_selector, render_dropdown_selector_disabled, render_radio_selector,
    render_radio_selector_with_disabled, render_radio_selector_with_icons, scrollable_dialog_body,
    scrollable_tab_panel, section_heading, vertical_align_icon,
};

pub(crate) use super::dropdown_presets_with_custom;

const TWIPS_PER_PT: f64 = 20.0;
const EMU_PER_PT: f64 = 12_700.0;

fn replace_optional_preview_image(
    slot: &mut Option<std::sync::Arc<gpui_kit::RenderImage>>,
    next: Option<std::sync::Arc<gpui_kit::RenderImage>>,
    drops: &mut Vec<std::sync::Arc<gpui_kit::RenderImage>>,
) {
    if let Some(prev) = slot.take() {
        drops.push(prev);
    }
    *slot = next;
}

mod font_state;
pub use self::font_state::{FontDialogState, FontDialogTab};

mod paragraph_state;
pub use self::paragraph_state::{ParagraphDialogState, ParagraphDialogTab, SpecialIndentKind};

mod tabs_state;
pub use self::tabs_state::{TabStopDraft, TabsDialogState};

mod borders_state;
pub use self::borders_state::BordersShadingDialogState;

mod paragraph_extras;
pub use self::paragraph_extras::{DropCapDialogState, LineNumbersDialogState};

mod list_state;
pub use self::list_state::MultilevelListDialogState;

mod page_state;
pub use self::page_state::{PageBordersDialogState, PageSetupDialogState};

mod table_state;
pub use self::table_state::{
    SplitCellDialogState, TableAdvancedTab, TableBorderScope, TablePropertiesDialogState,
};

mod table_tools;
pub use self::table_tools::{
    ConvertSeparatorKind, ConvertTextTableDialogState, TableFormulaDialogState,
    TableSortDialogState, TableSortKeyState,
};

mod image_state;
pub use self::image_state::{
    CompressImageDialogState, ImageDialogState, ImageDialogTab, ImageDimensionUnit,
};

mod shape_state;
pub use self::shape_state::{
    InsertShapeDialogState, InsertShapeSection, ShapeColorPresetSwatch, ShapePropertiesDialogState,
};

mod diagram_state;
pub use self::diagram_state::{BarcodeDialogState, SmartArtDialogState};

mod link_state;
pub use self::link_state::{BookmarkDialogState, HyperlinkDialogState};

mod reference_state;
pub use self::reference_state::{
    CaptionDialogState, CaptionLabelKind, CrossRefTargetItem, CrossReferenceDialogState,
    TableOfFiguresDialogState,
};

mod index_state;
pub use self::index_state::{
    IndexEntryOptionMode, InsertIndexDialogState, InsertIndexPreviewRow, MarkIndexEntryDialogState,
    MarkTocEntryDialogState,
};

mod citations;
pub use self::citations::{InsertCitationDialogState, ManageSourcesDialogState};

mod master_state;
pub use self::master_state::{MasterDocumentDialogState, MasterSubdocEntryMeta};

mod equation_state;
pub use self::equation_state::{
    EquationDialogState, EquationInputMode, EquationStructureCategory, EquationSymbolCategory,
    EquationSymbolItem, EquationTemplateItem,
};

mod media_state;
pub use self::media_state::{MediaOleDialogState, MediaOleTab, WatermarkDialogState};

mod insert_state;
pub use self::insert_state::{
    InsertSpecialDialogsState, InsertTableBorderPreset, InsertTableDialogState,
    InsertTableSizeMode, PasteSpecialDialogState, PasteSpecialMode,
};

mod content_controls;
pub use self::content_controls::{
    ContentControlDialogKind, ContentControlDialogState, ContentControlValidationKind,
};

mod validate_commands;

mod templates;

mod items;

mod hydrate_table_pr_advanced;
pub use self::hydrate_table_pr_advanced::locale_table_formula_formats;
use self::hydrate_table_pr_advanced::{
    collect_selected_paragraphs_for_dialog, collect_shape_link_targets, default_multilevel_levels,
    derive_style_id_from_name, extract_first_fn_inner, fallback_table_col_count,
    find_active_row_and_col, find_preceding_sibling_para, find_session_table_and_cell,
    first_row_cell_texts, first_row_has_tbl_header, format_byte_count, hydrate_cell_advanced,
    hydrate_table_pr_advanced, smartart_add_child_in, smartart_add_sibling_in, smartart_delete_in,
    smartart_demote_in, smartart_find_label, smartart_flatten_rows, smartart_max_seq,
    smartart_move_in, smartart_node_exists, smartart_nodes_to_json, smartart_nodes_valid,
    smartart_promote_in, smartart_total_nodes, smartart_update_label,
};

mod font_basic_tab;
use self::font_basic_tab::{
    append_equation_snippet, barcode_default_emu, barcode_default_payload,
    build_font_basic_tab_for_target, canonical_or_normalized, compute_relative_subdoc_path,
    equation_id_near_caret, equation_slot_template, find_direct_body_block_for_node,
    format_latex_error, format_source_summary, is_bib_lifecycle_protected,
    is_valid_linear_equation_text, sample_index_preview_entries, source_matches_query,
    strip_win_verbatim_prefix, validate_safe_hyperlink_str,
};
pub(crate) use self::font_basic_tab::{
    apply_manage_sources_input, apply_picked_media_ole_file, apply_picked_watermark_image,
    bib_source_type_label,
};
pub(super) use self::font_basic_tab::{build_font_dialog, font_body};

mod font_toggle_row;
pub(super) use self::font_toggle_row::border_style_options;
use self::font_toggle_row::render_border_style_pills;
pub(in crate::ui) use self::font_toggle_row::{
    border_style_stroke_pattern, painted_stroke_option_pill,
};
use self::font_toggle_row::{
    build_font_effects_row, build_font_stylistic_sets_grid, build_font_toggle_row,
    build_font_variable_axes_section, build_underline_selector,
    render_border_width_preset_dropdown,
};
pub(crate) use self::font_toggle_row::{
    insert_table_border_preset_icon, shape_dash_stroke_pattern, tab_leader_stroke_pattern,
};
#[cfg(test)]
pub(crate) use self::font_toggle_row::{line_stroke_geometry, underline_stroke_pattern};

mod paragraph;
pub(super) use self::paragraph::build_paragraph_dialog;

mod tabs_editor_fields;
pub(super) use self::tabs_editor_fields::build_borders_shading_dialog;
#[cfg(test)]
pub(crate) use self::tabs_editor_fields::orientation_icon;
use self::tabs_editor_fields::{
    build_borders_editor_fields, build_tabs_editor_fields, orientation_radio_option,
};
pub(crate) use self::tabs_editor_fields::{
    paper_format_dropdown_options, paper_format_option_label,
};

mod page;
pub(super) use self::page::{build_page_borders_dialog, build_page_setup_dialog};

mod table;
pub(super) use self::table::build_insert_table_dialog;
use self::table::{
    build_table_adv_nav_rail, build_table_adv_table_tab, push_insert_table_controls,
    render_h_align_pills, render_measure_unit_pills, render_v_align_pills, table_length_stepper,
};

mod advanced_table_tabs;
use self::advanced_table_tabs::{
    build_table_adv_borders_tab, build_table_adv_cell_tab, build_table_adv_col_tab,
    build_table_adv_pos_tab, build_table_adv_row_tab,
};

mod table_sort_dialog;
pub(super) use self::table_sort_dialog::{
    build_split_cell_dialog, build_table_formula_dialog, build_table_properties_dialog,
    build_table_sort_dialog,
};

mod compress_image_dialog;
#[cfg(test)]
pub(crate) use self::compress_image_dialog::image_dialog_visible_tabs;
pub(super) use self::compress_image_dialog::{
    build_compress_image_dialog, build_convert_text_table_dialog, build_image_dialog,
    is_shape_color_preset_active, swatch_checkmark_rgb,
};
use self::compress_image_dialog::{build_insert_shape_tile_grid, render_shape_tile_button};

mod shape;

pub(super) use self::shape::{build_insert_shape_dialog, build_shape_properties_dialog};

mod smartart_tree_toolbar;
pub(super) use self::smartart_tree_toolbar::build_smartart_dialog;
#[cfg(test)]
pub(super) use self::smartart_tree_toolbar::smartart_layout_card_descriptors;
use self::smartart_tree_toolbar::{
    build_barcode_ec_row, build_barcode_swatch_chip, build_barcode_symbology_tabs,
};

mod media;

pub(super) use self::media::{build_barcode_dialog, build_media_ole_dialog};

mod image;
pub(super) use self::image::{build_bookmark_dialog, build_hyperlink_dialog};
use self::image::{
    build_image_crop_section, build_image_metadata_section, build_image_size_wrap_section,
};

mod equation;
pub(super) use self::equation::{build_equation_dialog, build_watermark_dialog};

mod multilevel;
pub(super) use self::multilevel::{
    build_drop_cap_dialog, build_line_numbers_dialog, build_multilevel_list_dialog,
};

mod mark;
use self::mark::caption_label_pills;
#[cfg(test)]
pub(super) use self::mark::mark_toc_level_options;
pub(super) use self::mark::{
    build_cross_reference_dialog, build_insert_index_dialog, build_mark_index_entry_dialog,
    build_mark_toc_entry_dialog,
};

mod manage;
pub(super) use self::manage::{
    build_insert_citation_dialog, build_manage_sources_dialog, run_manage_sources_action,
    sync_manage_sources_inputs,
};

mod master;
pub(crate) use self::master::{apply_picked_master_subdocs, insert_picked_master_subdocs_batch};
pub(super) use self::master::{build_master_document_dialog, build_paste_special_dialog};

mod cc_validation_section;
#[cfg(test)]
pub(crate) use self::cc_validation_section::cc_list_update_button_enabled;
pub(super) use self::cc_validation_section::{
    build_content_control_dialog, find_body_sect_pr, parse_attr_i32,
};
use self::cc_validation_section::{
    build_table_border_edges, collect_document_bookmarks, find_enclosing_table_and_cell,
    first_table_row_is_header, insert_opt_or_null_str, non_empty_owned, parse_opt_finite_f64,
    parse_opt_tab_index, read_drawing_details, read_table_grid_widths, selected_paragraph_snippet,
    tab_align_str, tab_leader_str, validation_rule_to_json,
};

const TABLE_FORMULA_FUNCTION_CHIPS: [&str; 8] = [
    "SUM", "AVERAGE", "COUNT", "MIN", "MAX", "PRODUCT", "IF", "ROUND",
];

/// Office-style preset fill/outline color swatches for shape creation and formatting.
pub const SHAPE_PRESET_COLOR_SWATCHES: &[ShapeColorPresetSwatch] = &[
    ShapeColorPresetSwatch {
        id: "blue",
        label_key: "colorPicker.colors.blue",
        fill_hex: Some("4F81BD"),
        stroke_hex: Some("2F5597"),
    },
    ShapeColorPresetSwatch {
        id: "darkBlue",
        label_key: "colorPicker.colors.darkBlue",
        fill_hex: Some("4472C4"),
        stroke_hex: Some("2F528F"),
    },
    ShapeColorPresetSwatch {
        id: "orange",
        label_key: "colorPicker.colors.orange",
        fill_hex: Some("ED7D31"),
        stroke_hex: Some("AE5A21"),
    },
    ShapeColorPresetSwatch {
        id: "green",
        label_key: "colorPicker.colors.green",
        fill_hex: Some("70AD47"),
        stroke_hex: Some("507E32"),
    },
    ShapeColorPresetSwatch {
        id: "yellow",
        label_key: "colorPicker.colors.yellow",
        fill_hex: Some("FFC000"),
        stroke_hex: Some("BC8C00"),
    },
    ShapeColorPresetSwatch {
        id: "purple",
        label_key: "colorPicker.colors.purple",
        fill_hex: Some("7030A0"),
        stroke_hex: Some("512274"),
    },
    ShapeColorPresetSwatch {
        id: "lightBlue",
        label_key: "colorPicker.colors.lightBlue",
        fill_hex: Some("DDEBF7"),
        stroke_hex: Some("4472C4"),
    },
    ShapeColorPresetSwatch {
        id: "lightGray",
        label_key: "colorPicker.colors.lightGray",
        fill_hex: Some("F3F4F6"),
        stroke_hex: Some("374151"),
    },
];

#[derive(Debug, Clone)]
struct SmartArtFlatRow {
    id: String,
    label: String,
    depth: usize,
}

enum SmartArtDeleteRes {
    NotFound,
    Blocked,
    Deleted(Option<String>),
}

const BARCODE_FG_SWATCHES: [&str; 6] = ["000000", "1E293B", "1D4ED8", "7F1D1D", "14532D", "581C87"];
const BARCODE_BG_SWATCHES: [&str; 6] = ["FFFFFF", "F8FAFC", "FEF9C3", "E0F2FE", "FCE7F3", "ECFDF5"];

pub(crate) const ALL_CITATION_STYLES: [CitationStyle; 6] = [
    CitationStyle::Apa,
    CitationStyle::Mla,
    CitationStyle::Chicago,
    CitationStyle::Ieee,
    CitationStyle::Harvard,
    CitationStyle::Iso690,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FontEditorTarget {
    FontDialog,
    ParagraphFont,
}

impl FontEditorTarget {
    const fn keys(
        self,
    ) -> (
        &'static str,
        &'static str,
        &'static str,
        &'static str,
        &'static str,
    ) {
        match self {
            Self::FontDialog => (
                "font.family",
                "font.size",
                "font.letter_spacing",
                "font.position",
                "font.color",
            ),
            Self::ParagraphFont => (
                "para.font_family",
                "para.font_size",
                "para.font_ls",
                "para.font_pos",
                "para.font_color",
            ),
        }
    }

    const fn prefix(self) -> &'static str {
        match self {
            Self::FontDialog => "font",
            Self::ParagraphFont => "para-font",
        }
    }

    const fn color_selector_id(self) -> &'static str {
        match self {
            Self::FontDialog => "font-color-selector",
            Self::ParagraphFont => "para-font-color-selector",
        }
    }

    const fn clear_fmt_id(self) -> &'static str {
        match self {
            Self::FontDialog => "font-clear-fmt",
            Self::ParagraphFont => "para-font-clear-fmt",
        }
    }

    const fn state(self, host: &super::DialogHost) -> &FontDialogState {
        match self {
            Self::FontDialog => &host.font,
            Self::ParagraphFont => &host.paragraph.font,
        }
    }

    fn update_font(self, view: &mut AppWorkspaceView, f: impl FnOnce(&mut FontDialogState)) {
        match self {
            Self::FontDialog => f(&mut view.dialog_host.font),
            Self::ParagraphFont => {
                f(&mut view.dialog_host.paragraph.font);
                view.dialog_host.paragraph.font_dirty = true;
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum LineStrokePattern {
    Solid,
    Double,
    Thick,
    Dashed,
    Dotted,
    DashDot,
    Underscore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LineStrokeGeometry {
    pub y_fracs_hundredths: &'static [u16],
    pub thickness_tenths_px: u16,
    pub segments_hundredths: &'static [(u16, u16)],
}

const STROKE_SEG_FULL: &[(u16, u16)] = &[(0, 100)];
const STROKE_SEG_DASHED: &[(u16, u16)] = &[(0, 27), (36, 63), (72, 100)];
const STROKE_SEG_DOTTED: &[(u16, u16)] = &[(0, 11), (22, 33), (44, 55), (66, 77), (88, 100)];
const STROKE_SEG_DASHDOT: &[(u16, u16)] = &[(0, 30), (42, 52), (64, 94)];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabsEditorTarget {
    ParagraphTabs,
}

impl TabsEditorTarget {
    const fn pos_key(self) -> &'static str {
        let _ = self;
        "para.tab_pos"
    }

    const fn prefix(self) -> &'static str {
        let _ = self;
        "para-tab"
    }

    const fn state(self, host: &super::DialogHost) -> &TabsDialogState {
        let _ = self;
        &host.paragraph.tabs
    }

    fn update_tabs(self, view: &mut AppWorkspaceView, f: impl FnOnce(&mut TabsDialogState)) {
        let _ = self;
        f(&mut view.dialog_host.paragraph.tabs);
        view.dialog_host.paragraph.tabs_dirty = true;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BordersEditorTarget {
    BordersDialog,
    ParagraphBorders,
}

impl BordersEditorTarget {
    const fn keys(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::BordersDialog => ("borders.width", "borders.color", "borders.shading"),
            Self::ParagraphBorders => ("para.bdr_width", "para.bdr_color", "para.bdr_shading"),
        }
    }

    const fn prefix(self) -> &'static str {
        match self {
            Self::BordersDialog => "bdr",
            Self::ParagraphBorders => "para-bdr",
        }
    }

    const fn color_selector_id(self) -> &'static str {
        match self {
            Self::BordersDialog => "borders-color-selector",
            Self::ParagraphBorders => "para-bdr-color-selector",
        }
    }

    const fn shading_selector_id(self) -> &'static str {
        match self {
            Self::BordersDialog => "borders-shading-selector",
            Self::ParagraphBorders => "para-bdr-shading-selector",
        }
    }

    const fn return_dialog(self) -> ActiveDialog {
        match self {
            Self::BordersDialog => ActiveDialog::BordersAndShading,
            Self::ParagraphBorders => ActiveDialog::Paragraph,
        }
    }

    const fn state(self, host: &super::DialogHost) -> &BordersShadingDialogState {
        match self {
            Self::BordersDialog => &host.borders,
            Self::ParagraphBorders => &host.paragraph.borders,
        }
    }

    fn update_borders(
        self,
        view: &mut AppWorkspaceView,
        f: impl FnOnce(&mut BordersShadingDialogState),
    ) {
        match self {
            Self::BordersDialog => f(&mut view.dialog_host.borders),
            Self::ParagraphBorders => {
                f(&mut view.dialog_host.paragraph.borders);
                view.dialog_host.paragraph.borders_dirty = true;
            }
        }
    }
}

struct ShapeColorRowSpec<'a> {
    selector_id: &'static str,
    checkbox_id: &'static str,
    checkbox_label: String,
    checked: bool,
    current_hex: &'a str,
    field_key: &'static str,
    row_label: String,
    set_toggle: fn(&mut ShapePropertiesDialogState, bool),
    set_hex: fn(&mut ShapePropertiesDialogState, String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SmartArtLayoutCardDescriptor {
    pub(super) kind: rocx_contracts::SmartArtLayoutKind,
    pub(super) id: String,
    pub(super) label: String,
    pub(super) icon: IconName,
}

pub(super) fn build_caption_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let host = &ws.dialog_host;
    let st = &host.caption;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(caption_label_pills(st, weak.clone(), cat, cx));

    if st.label_kind == CaptionLabelKind::Custom {
        body.push(form_row(
            cat.translate("dialogs.caption.customLabel"),
            input_control(host, "cap.custom_label", 240.0),
            cx,
        ));
    }
    body.push(form_row(
        cat.translate("dialogs.caption.text"),
        input_control(host, "cap.text", 320.0),
        cx,
    ));

    let w_pos = weak.clone();
    let pos_options = [
        (true, cat.translate("dialogs.caption.above")),
        (false, cat.translate("dialogs.caption.below")),
    ];
    let pos_radio = render_radio_selector(
        "cap-pos-radio",
        &pos_options,
        st.position_above,
        true,
        move |above, _, app| {
            let _ = w_pos.update(app, |view, cx| {
                view.dialog_host.caption.position_above = above;
                cx.notify();
            });
        },
        cx,
    );
    body.push(form_row(
        cat.translate("dialogs.caption.position"),
        pos_radio,
        cx,
    ));

    let w_chap = weak.clone();
    body.push(render_checkbox_line(
        "cap-chapter-num",
        cat.translate("dialogs.caption.chapterNumber"),
        st.include_chapter_number,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_chap.update(app, |view, cx| {
                view.dialog_host.caption.include_chapter_number = next;
                cx.notify();
            });
        },
    ));

    let preview_box = div()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().muted)
        .text_sm()
        .child(st.preview_text());
    body.push(form_row(
        cat.translate("dialogs.caption.preview"),
        preview_box.into_any_element(),
        cx,
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.caption.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.caption.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

pub(super) fn build_table_of_figures_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.table_of_figures;
    let mut body: Vec<AnyElement> = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let labels = st.available_labels.clone();
    let selected_idx = labels.iter().position(|lbl| *lbl == st.selected_label);
    let w_lbl = weak.clone();
    let label_dd = render_dropdown_index_selector(
        "tof-lbl-dd",
        &st.available_labels,
        selected_idx,
        180.0,
        move |idx, _, app| {
            if let Some(owned) = labels.get(idx).cloned() {
                let _ = w_lbl.update(app, |view, cx| {
                    view.dialog_host.table_of_figures.selected_label = owned;
                    cx.notify();
                });
            }
        },
        cx,
    );
    body.push(form_row(
        cat.translate("dialogs.tableOfFigures.captionLabel"),
        label_dd,
        cx,
    ));

    let w_inc = weak.clone();
    body.push(render_checkbox_line(
        "tof-include-lbl",
        cat.translate("dialogs.tableOfFigures.includeLabelAndNumber"),
        st.include_label_and_number,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_inc.update(app, |view, cx| {
                view.dialog_host.table_of_figures.include_label_and_number = next;
                cx.notify();
            });
        },
    ));
    let w_hl = weak.clone();
    body.push(render_checkbox_line(
        "tof-hyperlink",
        cat.translate("dialogs.tableOfFigures.hyperlink"),
        st.hyperlink,
        move |checked, _, app| {
            let next = *checked;
            let _ = w_hl.update(app, |view, cx| {
                view.dialog_host.table_of_figures.hyperlink = next;
                cx.notify();
            });
        },
    ));

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                match view.dialog_host.table_of_figures.to_command() {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.table_of_figures.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

/// Canonical preset date formats offered inside the Content Control dialog.
pub const CONTENT_CONTROL_DATE_FORMAT_PRESETS: &[&str] = &[
    "YYYY-MM-DD",
    "MM/dd/yyyy",
    "dd/MM/yyyy",
    "MMMM d, yyyy",
    "yyyy/MM/dd",
];

/// Canonical lock policies exposed inside the Content Control dialog.
const CONTENT_CONTROL_LOCKS: [(ContentControlLock, &str, &str); 4] = [
    (
        ContentControlLock::Unlocked,
        "unlocked",
        "dialogs.contentControl.lockUnlocked",
    ),
    (
        ContentControlLock::SdtLocked,
        "sdtLocked",
        "dialogs.contentControl.lockSdtLocked",
    ),
    (
        ContentControlLock::ContentLocked,
        "contentLocked",
        "dialogs.contentControl.lockContentLocked",
    ),
    (
        ContentControlLock::SdtContentLocked,
        "sdtContentLocked",
        "dialogs.contentControl.lockSdtContentLocked",
    ),
];

#[cfg(test)]
mod tests;
