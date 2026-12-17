//! Document style catalog inspection, mutation, table style, and template import commands.

use std::collections::{BTreeMap, BTreeSet};

use rocx_contracts::NodeId;
use rocx_io::{FormatId, ImportOptions, TemplateOpenMode};
use rocx_layout::CaretPosition;
use rocx_store::{
    BorderEdgeWrite, DocumentProtectionEdit, LifecycleOp, MultilevelListSpec, NodeKind,
    OoxmlElement, OoxmlNode, OoxmlPart, OoxmlProperty, PageOrientation, SectionBreakType,
    SectionColumnsSpec, SectionPageSetupSpec, SectionVerticalAlign, SelectionMark, StoreRejection,
    StoryScope, StyleDefinition, StyleKind, StyleNumPr, StyleOp, StylePatch, TabStopWrite,
    TableBorderWrite, TableCellVerticalAlignment, TableStyleConditional, TableStylePatch,
    TableStyleRegion, ThemeColorSchemeSpec, ThemeFontSchemeSpec, TransactionOptions, TreeDocOp,
    TreePackageStore, get_style, list_numbering_definitions, list_styles,
    ops::find_element_in_part, read_document_protection, settings_part_id,
};
use serde::Serialize;
use serde_json::{Value, json};

use super::formatting::{
    apply_paragraph_transform, body_anchor_paragraph, extract_paragraph_d8,
    extract_run_d8_props_at_offset, extract_run_elem_d8_props, find_new_tail_paragraph_in_part,
    is_xml_safe, overlapping_run_elements, paragraph_has_sect_pr, parse_border_edges_array,
    parse_tab_stops_array, remove_props, run_elem_at_offset, run_slices_in_range,
    selected_run_ranges, validate_hex_rgb,
};
use super::{
    RegisteredCommand, check_selection_editable, collect_story_paragraphs, enabled_state,
    ensure_selection_editable, localized_disabled, localized_reason, obj_or_empty, opt_bool,
    opt_str, opt_u32, parse_double_opt_str, read_bounded_file, register_cmd, req_str,
    resolve_read_str, story_part, u32_to_usize, usize_to_u32,
};
use crate::error::CommandError;
use crate::keymap::{KeyPlatform, ShortcutKeyChord, chord_to_word_kcm};
use crate::selection::DocumentSelection;
use crate::session::EditorSession;

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "style.list",
        false,
        false,
        can_always,
        exec_style_list,
    );
    register_cmd(
        entries,
        "style.get",
        false,
        false,
        can_always,
        exec_style_get,
    );
    register_cmd(
        entries,
        "style.create",
        true,
        true,
        can_always,
        exec_style_create,
    );
    register_cmd(
        entries,
        "style.modify",
        true,
        true,
        can_always,
        exec_style_modify,
    );
    register_cmd(
        entries,
        "style.delete",
        true,
        true,
        can_always,
        exec_style_delete,
    );
    register_cmd(
        entries,
        "style.rename",
        true,
        true,
        can_always,
        exec_style_rename,
    );
    register_cmd(
        entries,
        "style.modifyTableStyle",
        true,
        true,
        can_always,
        exec_style_modify_table_style,
    );
    register_cmd(
        entries,
        "style.createTableStyle",
        true,
        true,
        can_always,
        exec_style_create_table_style,
    );
    register_cmd(
        entries,
        "style.duplicateTableStyle",
        true,
        true,
        can_always,
        exec_style_duplicate_table_style,
    );
    register_cmd(
        entries,
        "style.updateFromSelection",
        true,
        true,
        can_style_update_from_selection,
        exec_style_update_from_selection,
    );
    register_cmd(
        entries,
        "style.selectAllInstances",
        false,
        false,
        can_style_select_all,
        exec_style_select_all_instances,
    );
    register_cmd(
        entries,
        "style.importFromTemplate",
        true,
        true,
        can_always,
        exec_style_import_from_template,
    );
    register_cmd(
        entries,
        "style.apply",
        true,
        true,
        can_style_apply,
        exec_style_apply,
    );
    register_cmd(
        entries,
        "style.listShortcuts",
        false,
        false,
        can_always,
        exec_style_list_shortcuts,
    );
    register_cmd(
        entries,
        "section.listPresets",
        false,
        false,
        can_always,
        exec_section_list_presets,
    );
    register_cmd(
        entries,
        "section.applyPreset",
        true,
        true,
        can_section_preset,
        exec_section_apply_preset,
    );
    register_cmd(
        entries,
        "design.applyTheme",
        true,
        true,
        can_design_edit,
        exec_design_apply_theme,
    );
    register_cmd(
        entries,
        "design.applyColorScheme",
        true,
        true,
        can_design_edit,
        exec_design_apply_color_scheme,
    );
    register_cmd(
        entries,
        "design.applyFontScheme",
        true,
        true,
        can_design_edit,
        exec_design_apply_font_scheme,
    );
}

/// Curated built-in OOXML document theme preset descriptor shared by commands and desktop chrome.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemePresetInfo {
    /// Canonical OOXML theme/scheme identifier (`"Office"`, `"Facet"`, etc.).
    pub id: &'static str,
    /// Localization key in `rocx-i18n` (`"design.preset.office"`, etc.).
    pub label_key: &'static str,
    /// Dark 1 RGB hex (`dk1`).
    pub dk1: &'static str,
    /// Light 1 RGB hex (`lt1`).
    pub lt1: &'static str,
    /// Dark 2 RGB hex (`dk2`).
    pub dk2: &'static str,
    /// Light 2 RGB hex (`lt2`).
    pub lt2: &'static str,
    /// Accent 1..6 RGB hex slots (`a:accent1..a:accent6`).
    pub accents: [&'static str; 6],
    /// Hyperlink RGB hex (`a:hlink`).
    pub hlink: &'static str,
    /// Followed hyperlink RGB hex (`a:folHlink`).
    pub fol_hlink: &'static str,
    /// Major (heading) Latin typeface (`a:majorFont/a:latin`).
    pub major_latin: &'static str,
    /// Minor (body) Latin typeface (`a:minorFont/a:latin`).
    pub minor_latin: &'static str,
}

impl ThemePresetInfo {
    /// Converts this preset's 12 color slots into a [`ThemeColorSchemeSpec`].
    #[must_use]
    pub fn to_color_spec(&self) -> ThemeColorSchemeSpec {
        ThemeColorSchemeSpec {
            name: self.id.to_owned(),
            dk1: self.dk1.to_owned(),
            lt1: self.lt1.to_owned(),
            dk2: self.dk2.to_owned(),
            lt2: self.lt2.to_owned(),
            accent1: self.accents[0].to_owned(),
            accent2: self.accents[1].to_owned(),
            accent3: self.accents[2].to_owned(),
            accent4: self.accents[3].to_owned(),
            accent5: self.accents[4].to_owned(),
            accent6: self.accents[5].to_owned(),
            hlink: self.hlink.to_owned(),
            fol_hlink: self.fol_hlink.to_owned(),
        }
    }

    /// Converts this preset's heading/body fonts into a [`ThemeFontSchemeSpec`].
    #[must_use]
    pub fn to_font_spec(&self) -> ThemeFontSchemeSpec {
        ThemeFontSchemeSpec {
            name: self.id.to_owned(),
            major_latin: self.major_latin.to_owned(),
            minor_latin: self.minor_latin.to_owned(),
            major_east_asia: None,
            minor_east_asia: None,
            major_cs: None,
            minor_cs: None,
        }
    }
}

/// Curated built-in OOXML document themes (`Office`, `Facet`, `Integral`, `Ion`, `Organic`, `Slate`).
pub const THEME_PRESETS: &[ThemePresetInfo] = &[
    ThemePresetInfo {
        id: "Office",
        label_key: "design.preset.office",
        dk1: "000000",
        lt1: "FFFFFF",
        dk2: "44546A",
        lt2: "E7E6E6",
        accents: ["4472C4", "ED7D31", "A5A5A5", "FFC000", "5B9BD5", "70AD47"],
        hlink: "0563C1",
        fol_hlink: "954F72",
        major_latin: "Calibri Light",
        minor_latin: "Calibri",
    },
    ThemePresetInfo {
        id: "Facet",
        label_key: "design.preset.facet",
        dk1: "000000",
        lt1: "FFFFFF",
        dk2: "2C3C43",
        lt2: "ECECEC",
        accents: ["90C226", "54A021", "E6B91E", "E76618", "C42F1A", "918655"],
        hlink: "99CA3C",
        fol_hlink: "B9D181",
        major_latin: "Trebuchet MS",
        minor_latin: "Trebuchet MS",
    },
    ThemePresetInfo {
        id: "Integral",
        label_key: "design.preset.integral",
        dk1: "000000",
        lt1: "FFFFFF",
        dk2: "335B74",
        lt2: "DFE3E5",
        accents: ["1CADE4", "2683C6", "27CED7", "42BA97", "3E8853", "62A39F"],
        hlink: "6BB76D",
        fol_hlink: "95C496",
        major_latin: "Tw Cen MT Condensed",
        minor_latin: "Tw Cen MT",
    },
    ThemePresetInfo {
        id: "Ion",
        label_key: "design.preset.ion",
        dk1: "000000",
        lt1: "FFFFFF",
        dk2: "3B3838",
        lt2: "E7E6E6",
        accents: ["B01513", "EA6312", "E6B729", "6AAC90", "54849A", "9E5E9B"],
        hlink: "58C1BA",
        fol_hlink: "90A8B1",
        major_latin: "Century Gothic",
        minor_latin: "Century Gothic",
    },
    ThemePresetInfo {
        id: "Organic",
        label_key: "design.preset.organic",
        dk1: "000000",
        lt1: "FFFFFF",
        dk2: "212121",
        lt2: "D8D9D1",
        accents: ["83992A", "3C9770", "44709D", "A23C33", "D97828", "DEB340"],
        hlink: "9AB2B2",
        fol_hlink: "B1B29A",
        major_latin: "Garamond",
        minor_latin: "Garamond",
    },
    ThemePresetInfo {
        id: "Slate",
        label_key: "design.preset.slate",
        dk1: "000000",
        lt1: "FFFFFF",
        dk2: "323B43",
        lt2: "E9EBEE",
        accents: ["4A607A", "6885A3", "89A6C7", "A86442", "C28A5B", "6A8A73"],
        hlink: "3A6B9F",
        fol_hlink: "6C809A",
        major_latin: "Segoe UI Light",
        minor_latin: "Segoe UI",
    },
];

mod style;
use self::style::{
    can_always, can_design_edit, can_section_preset, can_style_apply, can_style_select_all,
    can_style_update_from_selection, exec_style_apply, exec_style_create, exec_style_delete,
    exec_style_get, exec_style_list, exec_style_list_shortcuts, exec_style_modify,
    exec_style_rename, find_child_wml, parse_opt_border_writes, parse_opt_cell_vertical_align,
    parse_table_style_region,
};
pub use self::style::{find_section_page_preset, find_theme_preset, selection_styles};

mod section_preset;
pub(crate) use self::section_preset::resolve_section_index_and_elem;
use self::section_preset::{
    exec_design_apply_color_scheme, exec_design_apply_font_scheme, exec_design_apply_theme,
    exec_section_apply_preset, exec_section_list_presets, exec_style_create_table_style,
    exec_style_duplicate_table_style, exec_style_modify_table_style,
    exec_style_select_all_instances, exec_style_update_from_selection, parse_opt_prop_list,
    parse_style_kind,
};

/// Curated OOXML section page-layout preset descriptor (`<w:sectPr>` + `<w:mirrorMargins/>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SectionPagePresetInfo {
    /// Canonical preset identifier (`"StandardPortrait"`, `"BookFacingSpread"`, etc.).
    pub id: &'static str,
    /// Localization key in `rocx-i18n` (`"sectionPreset.standardPortrait"`, etc.).
    pub name_key: &'static str,
    /// Description localization key in `rocx-i18n`.
    pub description_key: &'static str,
    /// Page width in twips (`<w:pgSz/@w:w>`).
    pub page_width_twips: i32,
    /// Page height in twips (`<w:pgSz/@w:h>`).
    pub page_height_twips: i32,
    /// Page orientation (`<w:pgSz/@w:orient>`).
    pub orientation: PageOrientation,
    /// Top margin in twips (`<w:pgMar/@w:top>`).
    pub margin_top_twips: i32,
    /// Right / outside margin in twips (`<w:pgMar/@w:right>`).
    pub margin_right_twips: i32,
    /// Bottom margin in twips (`<w:pgMar/@w:bottom>`).
    pub margin_bottom_twips: i32,
    /// Left / inside margin in twips (`<w:pgMar/@w:left>`).
    pub margin_left_twips: i32,
    /// Binding gutter in twips (`<w:pgMar/@w:gutter>`).
    pub gutter_twips: i32,
    /// Equal-width column count (`<w:cols/@w:num>`).
    pub columns: u16,
    /// Inter-column spacing in twips (`<w:cols/@w:space>`).
    pub column_space_twips: i32,
    /// Vertical column divider rule (`<w:cols/@w:sep>`).
    pub column_separator: bool,
    /// Vertical page text alignment (`<w:vAlign>`).
    pub vertical_align: SectionVerticalAlign,
    /// Different first page header/footer (`<w:titlePg/>`).
    pub different_first_page: bool,
    /// Facing-page mirror margins (`word/settings.xml/<w:mirrorMargins/>`).
    pub mirror_margins: bool,
}

impl SectionPagePresetInfo {
    /// Builds a [`SectionPageSetupSpec`] targeting `anchor_paragraph_id` (`None` = whole document).
    #[must_use]
    pub fn to_page_setup_spec(&self, anchor_paragraph_id: Option<NodeId>) -> SectionPageSetupSpec {
        SectionPageSetupSpec {
            page_width_twips: Some(self.page_width_twips),
            page_height_twips: Some(self.page_height_twips),
            orientation: Some(self.orientation),
            margin_top_twips: Some(self.margin_top_twips),
            margin_right_twips: Some(self.margin_right_twips),
            margin_bottom_twips: Some(self.margin_bottom_twips),
            margin_left_twips: Some(self.margin_left_twips),
            header_distance_twips: None,
            footer_distance_twips: None,
            gutter_twips: Some(self.gutter_twips),
            rtl_gutter: Some(false),
            vertical_align: Some(self.vertical_align),
            columns: Some(SectionColumnsSpec {
                count: usize::from(self.columns),
                space_twips: Some(self.column_space_twips),
                equal_width: true,
                separator: self.column_separator,
                custom_cols: Vec::new(),
            }),
            page_borders: None,
            anchor_paragraph_id,
            section_index: None,
        }
    }
}

/// Curated Word/OOXML section page-layout presets (`StandardPortrait`, `StandardLandscape`,
/// `BookFacingSpread`, `TwoColumnAcademic`, `CompactNarrow`, `ExecutiveA4`).
pub const SECTION_PAGE_PRESETS: &[SectionPagePresetInfo] = &[
    SectionPagePresetInfo {
        id: "StandardPortrait",
        name_key: "sectionPreset.standardPortrait",
        description_key: "sectionPreset.standardPortraitDesc",
        page_width_twips: 12_240,
        page_height_twips: 15_840,
        orientation: PageOrientation::Portrait,
        margin_top_twips: 1_440,
        margin_right_twips: 1_440,
        margin_bottom_twips: 1_440,
        margin_left_twips: 1_440,
        gutter_twips: 0,
        columns: 1,
        column_space_twips: 720,
        column_separator: false,
        vertical_align: SectionVerticalAlign::Top,
        different_first_page: false,
        mirror_margins: false,
    },
    SectionPagePresetInfo {
        id: "StandardLandscape",
        name_key: "sectionPreset.standardLandscape",
        description_key: "sectionPreset.standardLandscapeDesc",
        page_width_twips: 15_840,
        page_height_twips: 12_240,
        orientation: PageOrientation::Landscape,
        margin_top_twips: 1_440,
        margin_right_twips: 1_440,
        margin_bottom_twips: 1_440,
        margin_left_twips: 1_440,
        gutter_twips: 0,
        columns: 1,
        column_space_twips: 720,
        column_separator: false,
        vertical_align: SectionVerticalAlign::Top,
        different_first_page: false,
        mirror_margins: false,
    },
    SectionPagePresetInfo {
        id: "BookFacingSpread",
        name_key: "sectionPreset.bookFacingSpread",
        description_key: "sectionPreset.bookFacingSpreadDesc",
        page_width_twips: 12_240,
        page_height_twips: 15_840,
        orientation: PageOrientation::Portrait,
        margin_top_twips: 1_440,
        margin_right_twips: 1_440,
        margin_bottom_twips: 1_440,
        margin_left_twips: 1_800,
        gutter_twips: 360,
        columns: 1,
        column_space_twips: 720,
        column_separator: false,
        vertical_align: SectionVerticalAlign::Top,
        different_first_page: true,
        mirror_margins: true,
    },
    SectionPagePresetInfo {
        id: "TwoColumnAcademic",
        name_key: "sectionPreset.twoColumnAcademic",
        description_key: "sectionPreset.twoColumnAcademicDesc",
        page_width_twips: 12_240,
        page_height_twips: 15_840,
        orientation: PageOrientation::Portrait,
        margin_top_twips: 1_440,
        margin_right_twips: 1_080,
        margin_bottom_twips: 1_440,
        margin_left_twips: 1_080,
        gutter_twips: 0,
        columns: 2,
        column_space_twips: 720,
        column_separator: true,
        vertical_align: SectionVerticalAlign::Top,
        different_first_page: false,
        mirror_margins: false,
    },
    SectionPagePresetInfo {
        id: "CompactNarrow",
        name_key: "sectionPreset.compactNarrow",
        description_key: "sectionPreset.compactNarrowDesc",
        page_width_twips: 12_240,
        page_height_twips: 15_840,
        orientation: PageOrientation::Portrait,
        margin_top_twips: 720,
        margin_right_twips: 720,
        margin_bottom_twips: 720,
        margin_left_twips: 720,
        gutter_twips: 0,
        columns: 1,
        column_space_twips: 720,
        column_separator: false,
        vertical_align: SectionVerticalAlign::Top,
        different_first_page: false,
        mirror_margins: false,
    },
    SectionPagePresetInfo {
        id: "ExecutiveA4",
        name_key: "sectionPreset.executiveA4",
        description_key: "sectionPreset.executiveA4Desc",
        page_width_twips: 11_906,
        page_height_twips: 16_838,
        orientation: PageOrientation::Portrait,
        margin_top_twips: 1_440,
        margin_right_twips: 1_440,
        margin_bottom_twips: 1_440,
        margin_left_twips: 1_440,
        gutter_twips: 0,
        columns: 1,
        column_space_twips: 720,
        column_separator: false,
        vertical_align: SectionVerticalAlign::Top,
        different_first_page: true,
        mirror_margins: false,
    },
];

const MAX_STYLE_ID_LEN: usize = 256;

/// Common style IDs and mixed flags for a text selection. Caret handling
/// (including pending formatting) remains with the caret resolver.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SelectionStyles {
    pub paragraph: Option<String>,
    pub character: Option<String>,
    pub mixed_paragraph: bool,
    pub mixed_character: bool,
}

struct StyleNumberingPresetReq {
    preset_id: String,
    ilvl: u8,
}

struct ApplyPresetPlan {
    preset: &'static SectionPagePresetInfo,
    insert_break: bool,
    break_type: SectionBreakType,
    whole_doc: bool,
    head_id: NodeId,
    final_split_off: usize,
    already_has_sect: bool,
    delete_ops: Vec<TreeDocOp>,
    anchor_pid: Option<NodeId>,
}

/// R7 sandbox-gated bounded template import reads.
fn exec_style_import_from_template(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw_path = req_str(map, "path")?;
    let path = resolve_read_str(session, raw_path)?;
    let max_bytes = session.resource_limits().max_package_bytes;
    let bytes = read_bounded_file(&path, max_bytes)?;
    let import_opts = ImportOptions {
        limits: *session.resource_limits(),
        source_path: Some(path),
        template_open_mode: TemplateOpenMode::EditTemplate,
        ..ImportOptions::default()
    };
    let sandboxed = session.import_via_sandbox_or_custom(
        &FormatId::Dotx,
        &bytes,
        &import_opts,
        &rocx_sandbox::SandboxPolicy::standard(),
    )?;
    let outcome = sandboxed.import;

    let style_ids: Option<Vec<String>> = match map.get("styleIds") {
        None | Some(Value::Null) => None,
        Some(Value::Array(arr)) => {
            let mut set = BTreeSet::new();
            for item in arr {
                let id = item.as_str().ok_or_else(|| {
                    CommandError::BadRequest("`styleIds` items must be strings".to_owned())
                })?;
                set.insert(id.to_owned());
            }
            Some(set.into_iter().collect())
        }
        Some(_) => {
            return Err(CommandError::BadRequest(
                "`styleIds` must be string array".to_owned(),
            ));
        }
    };
    let include_doc_defaults = opt_bool(map, "includeDocDefaults")?.unwrap_or(false);
    let overwrite_existing = opt_bool(map, "overwrite")?.unwrap_or(false);
    let count = style_ids
        .as_ref()
        .map_or_else(|| list_styles(&outcome.package).len(), Vec::len);
    session.apply_style_op(
        StyleOp::ImportStylesFromTemplate {
            source: outcome.package,
            style_ids,
            include_doc_defaults,
            overwrite_existing,
        },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "importedRequestedCount": count })))
}

#[cfg(test)]
mod tests;
