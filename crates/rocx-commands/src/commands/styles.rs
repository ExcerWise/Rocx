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

/// Looks up one built-in theme preset by case-insensitive identifier (`"Office"`, `"Facet"`, etc.).
#[must_use]
pub fn find_theme_preset(name: &str) -> Option<&'static ThemePresetInfo> {
    let trimmed = name.trim();
    THEME_PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(trimmed))
}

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

/// Looks up one built-in section page-layout preset by case-insensitive identifier.
#[must_use]
pub fn find_section_page_preset(name: &str) -> Option<&'static SectionPagePresetInfo> {
    let trimmed = name.trim();
    SECTION_PAGE_PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(trimmed))
}

fn can_always(_session: &EditorSession) -> super::CanExecuteState {
    enabled_state(false)
}

fn can_section_preset(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    enabled_state(false)
}

fn can_style_update_from_selection(session: &EditorSession) -> super::CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced && prot.edit != DocumentProtectionEdit::None {
        return localized_disabled(session, "disabledReason.viewing");
    }
    if story_part(session.package(), session.selection().story()).is_none() {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    enabled_state(false)
}

fn can_style_select_all(session: &EditorSession) -> super::CanExecuteState {
    if !session.story_has_any_paragraph(&StoryScope::Body) {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    enabled_state(false)
}

fn can_design_edit(session: &EditorSession) -> super::CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced && prot.edit != DocumentProtectionEdit::None {
        return localized_disabled(session, "disabledReason.viewing");
    }
    enabled_state(false)
}

fn can_style_apply(session: &EditorSession) -> super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let active = active_non_default_style_present(session);
    enabled_state(active)
}

fn active_non_default_style_present(session: &EditorSession) -> bool {
    let story = session.selection().story();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let Some(part) = story_part(session.package(), story) else {
        return false;
    };
    let Some(para) = find_element_in_part(part, ordered.start.paragraph_id) else {
        return false;
    };
    if para_has_non_default_pstyle(para) {
        return true;
    }
    if is_collapsed {
        if let Some(pending) = session.pending_run_props()
            && let Some(rstyle) = pending.iter().find(|p| p.local_name == "rStyle")
        {
            return rstyle
                .attributes
                .get("val")
                .is_some_and(|v| v != "DefaultParagraphFont");
        }
        let final_off = session.projected_to_final_caret(
            story,
            ordered.start.paragraph_id,
            u32_to_usize(ordered.start.utf16_offset),
        );
        return match run_elem_at_offset(para, final_off) {
            Some(run) => run_has_non_default_rstyle(run),
            None => para_mark_has_non_default_rstyle(para),
        };
    }
    let Ok(ranges) = selected_run_ranges(session, story, &ordered) else {
        return para_mark_has_non_default_rstyle(para);
    };
    let mut runs = Vec::new();
    for (pid, fs, fe) in ranges {
        if pid == ordered.start.paragraph_id {
            runs.extend(overlapping_run_elements(para, fs, fe));
        }
    }
    if runs.is_empty() {
        return para_mark_has_non_default_rstyle(para);
    }
    runs.into_iter().all(run_has_non_default_rstyle)
}

fn find_child_wml<'a>(elem: &'a OoxmlElement, local_name: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local_name))
        .map(std::ops::Deref::deref)
}

fn para_has_non_default_pstyle(para: &OoxmlElement) -> bool {
    find_child_wml(para, "pPr")
        .and_then(|ppr| find_child_wml(ppr, "pStyle"))
        .and_then(|ps| ps.wml_attr("val"))
        .is_some_and(|v| v != "Normal")
}

fn rpr_has_non_default_rstyle(rpr: &OoxmlElement) -> bool {
    find_child_wml(rpr, "rStyle")
        .and_then(|rs| rs.wml_attr("val"))
        .is_some_and(|v| v != "DefaultParagraphFont")
}

fn run_has_non_default_rstyle(run: &OoxmlElement) -> bool {
    find_child_wml(run, "rPr").is_some_and(rpr_has_non_default_rstyle)
}

fn para_mark_has_non_default_rstyle(para: &OoxmlElement) -> bool {
    find_child_wml(para, "pPr")
        .and_then(|ppr| find_child_wml(ppr, "rPr"))
        .is_some_and(rpr_has_non_default_rstyle)
}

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

pub fn selection_styles(session: &EditorSession) -> Option<SelectionStyles> {
    if session.selection().is_collapsed() {
        return None;
    }
    let story = session.selection().story();
    let part = story_part(session.package(), story)?;
    let ordered = session.ordered_selection();
    let mut result = SelectionStyles::default();
    let mut first_run = true;
    for pid in super::formatting::selected_paragraphs(session, story, &ordered).ok()? {
        let p = find_element_in_part(part, pid)?;
        let id = find_child_wml(p, "pPr")
            .and_then(|pr| find_child_wml(pr, "pStyle"))
            .and_then(|el| el.wml_attr("val"))
            .unwrap_or("Normal");
        if let Some(first) = &result.paragraph {
            result.mixed_paragraph |= first != id;
        } else {
            result.paragraph = Some(id.to_owned());
        }
    }
    for (pid, start, end) in selected_run_ranges(session, story, &ordered).ok()? {
        let p = find_element_in_part(part, pid)?;
        for run in overlapping_run_elements(p, start, end) {
            let id = find_child_wml(run, "rPr")
                .and_then(|pr| find_child_wml(pr, "rStyle"))
                .and_then(|el| el.wml_attr("val"));
            if first_run {
                result.character = id.map(str::to_owned);
                first_run = false;
            } else if result.character.as_deref() != id {
                result.mixed_character = true;
                return Some(result);
            }
        }
    }
    Some(result)
}

fn exec_style_apply(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = req_str(map, "styleId")?.to_owned();
    if style_id.is_empty() || style_id.len() > MAX_STYLE_ID_LEN || !is_xml_safe(&style_id) {
        return Err(CommandError::BadRequest(
            "invalid `styleId` parameter".to_owned(),
        ));
    }
    let kind = resolve_applicable_style_kind(session, &style_id)?;
    match kind {
        StyleKind::Paragraph => apply_paragraph_style(session, &style_id),
        StyleKind::Character => {
            let whole = opt_bool(map, "wholeParagraphs")?.unwrap_or(false);
            if whole
                && let Some(link) = get_style(session.package(), &style_id).and_then(|def| def.link)
                && get_style(session.package(), &link)
                    .is_some_and(|def| def.kind == StyleKind::Paragraph)
            {
                return apply_paragraph_style(session, &link);
            }
            apply_character_style(session, &style_id, whole)
        }
        StyleKind::Table | StyleKind::Numbering => Err(CommandError::BadRequest(format!(
            "style `{style_id}` cannot be applied by `style.apply`"
        ))),
    }
}

fn resolve_applicable_style_kind(
    session: &EditorSession,
    style_id: &str,
) -> Result<StyleKind, CommandError> {
    if let Some(def) = get_style(session.package(), style_id) {
        return Ok(def.kind);
    }
    if style_id == "DefaultParagraphFont" {
        return Ok(StyleKind::Character);
    }
    Err(CommandError::BadRequest(format!(
        "style `{style_id}` does not exist"
    )))
}

fn apply_paragraph_style(
    session: &mut EditorSession,
    style_id: &str,
) -> Result<(bool, Value), CommandError> {
    apply_paragraph_transform(session, |props| {
        remove_props(props, &["pStyle"]);
        props.push(OoxmlProperty::val("pStyle", style_id));
    })?;
    Ok((true, json!({ "styleId": style_id, "kind": "paragraph" })))
}

fn apply_character_style(
    session: &mut EditorSession,
    style_id: &str,
    whole_paragraphs: bool,
) -> Result<(bool, Value), CommandError> {
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    if session.selection().is_collapsed() {
        let mut next = {
            let part = story_part(session.package(), &story)
                .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
            let para = find_element_in_part(part, ordered.start.paragraph_id)
                .ok_or_else(|| CommandError::BadRequest("caret paragraph missing".to_owned()))?;
            session
                .pending_run_props()
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| {
                    let final_off = session.projected_to_final_caret(
                        &story,
                        ordered.start.paragraph_id,
                        u32_to_usize(ordered.start.utf16_offset),
                    );
                    extract_run_d8_props_at_offset(para, final_off)
                })
        };
        remove_props(&mut next, &["rStyle"]);
        next.push(OoxmlProperty::val("rStyle", style_id));
        let mut ops = if whole_paragraphs {
            build_character_style_ops(session, &story, &ordered, style_id, true)?
        } else {
            Vec::new()
        };
        ops.push(TreeDocOp::SetParagraphMarkProperties {
            paragraph_id: ordered.start.paragraph_id,
            properties: next.clone(),
        });
        session.transact_story(story, ops, TransactionOptions::interactive())?;
        session.set_pending_run_props(Some(next));
        return Ok((true, json!({ "styleId": style_id, "kind": "character" })));
    }

    let ops = build_character_style_ops(session, &story, &ordered, style_id, whole_paragraphs)?;
    let changed = !ops.is_empty();
    if changed {
        session.transact_story(story, ops, TransactionOptions::interactive())?;
    }
    session.set_pending_run_props(None);
    Ok((changed, json!({ "styleId": style_id, "kind": "character" })))
}

fn build_character_style_ops(
    session: &EditorSession,
    story: &rocx_store::StoryScope,
    ordered: &crate::selection::OrderedSelection,
    style_id: &str,
    whole_paragraphs: bool,
) -> Result<Vec<TreeDocOp>, CommandError> {
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let mut ops = Vec::new();
    let ranges = if whole_paragraphs {
        let mut spans = Vec::new();
        for pid in super::formatting::selected_paragraphs(session, story, ordered)? {
            let Some(para) = find_element_in_part(part, pid) else {
                continue;
            };
            let length = session.project_paragraph_text(para).encode_utf16().count();
            if length == 0 && !session.selection().is_collapsed() {
                let mut properties = extract_run_d8_props_at_offset(para, 0);
                remove_props(&mut properties, &["rStyle"]);
                properties.push(OoxmlProperty::val("rStyle", style_id));
                ops.push(TreeDocOp::SetParagraphMarkProperties {
                    paragraph_id: pid,
                    properties,
                });
            } else {
                spans.extend(
                    session
                        .projected_to_final_ranges(story, pid, 0, length)
                        .into_iter()
                        .map(|(start, end)| (pid, start, end)),
                );
            }
        }
        spans
    } else {
        selected_run_ranges(session, story, ordered)?
    };
    for (pid, start, end) in ranges {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        for (cs, ce, run) in run_slices_in_range(para, start, end) {
            let mut props = extract_run_elem_d8_props(run);
            remove_props(&mut props, &["rStyle"]);
            props.push(OoxmlProperty::val("rStyle", style_id));
            ops.push(TreeDocOp::SetRunProperties {
                paragraph_id: pid,
                start: cs,
                end: ce,
                properties: props,
            });
        }
    }
    Ok(ops)
}

fn exec_style_list(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let kind_filter = match opt_str(map, "kind")? {
        None => None,
        Some(raw) => Some(parse_style_kind(raw)?),
    };
    let styles: Vec<StyleDefinition> = list_styles(session.package())
        .into_iter()
        .filter(|s| kind_filter.is_none_or(|k| s.kind == k))
        .collect();
    let payload = serde_json::to_value(&styles)
        .map_err(|e| CommandError::InternalError(format!("style serialization error: {e}")))?;
    Ok((false, json!({ "styles": payload })))
}

fn exec_style_get(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = req_str(map, "styleId")?;
    let def = get_style(session.package(), style_id)
        .ok_or_else(|| CommandError::BadRequest(format!("style `{style_id}` does not exist")))?;
    let payload = serde_json::to_value(&def)
        .map_err(|e| CommandError::InternalError(format!("style serialization error: {e}")))?;
    let shortcut = session
        .style_shortcuts()
        .into_iter()
        .find(|(id, _)| id == style_id)
        .map(|(_, chord)| chord);
    Ok((false, json!({ "style": payload, "shortcut": shortcut })))
}

fn exec_style_list_shortcuts(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let entries: Vec<Value> = session
        .style_shortcuts()
        .into_iter()
        .map(|(style_id, shortcut)| json!({ "styleId": style_id, "shortcut": shortcut }))
        .collect();
    Ok((false, json!({ "shortcuts": entries })))
}

fn current_key_platform() -> KeyPlatform {
    if cfg!(target_os = "macos") {
        KeyPlatform::MacOs
    } else {
        KeyPlatform::Windows
    }
}

fn parse_opt_style_borders(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Vec<BorderEdgeWrite>>, CommandError> {
    let Some(raw) = map.get("pBorders").or_else(|| map.get("p_borders")) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(Some(Vec::new()));
    }
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`pBorders` must be an array".to_owned()))?;
    parse_border_edges_array(arr, true).map(Some)
}

fn parse_opt_style_tabs(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Vec<TabStopWrite>>, CommandError> {
    let Some(raw) = map.get("pTabs").or_else(|| map.get("p_tabs")) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(Some(Vec::new()));
    }
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`pTabs` must be an array".to_owned()))?;
    parse_tab_stops_array(arr).map(Some)
}

fn parse_opt_style_num_pr(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Option<StyleNumPr>>, CommandError> {
    let Some(raw) = map.get("pNumPr").or_else(|| map.get("p_num_pr")) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(Some(None));
    }
    let parsed: StyleNumPr = serde_json::from_value(raw.clone())
        .map_err(|e| CommandError::BadRequest(format!("invalid `pNumPr`: {e}")))?;
    Ok(Some(Some(parsed)))
}

struct StyleNumberingPresetReq {
    preset_id: String,
    ilvl: u8,
}

fn parse_opt_numbering_preset(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<StyleNumberingPresetReq>, CommandError> {
    let Some(raw) = map.get("numberingPreset") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let obj = raw.as_object().ok_or_else(|| {
        CommandError::BadRequest("`numberingPreset` must be an object".to_owned())
    })?;
    let preset_id = req_str(obj, "preset")?.to_owned();
    let ilvl_u32 = opt_u32(obj, "ilvl")?.unwrap_or(0);
    let ilvl = u8::try_from(ilvl_u32)
        .ok()
        .filter(|&l| l <= 8)
        .ok_or_else(|| CommandError::BadRequest("`numberingPreset.ilvl` must be 0..=8".to_owned()))?;
    Ok(Some(StyleNumberingPresetReq { preset_id, ilvl }))
}

fn parse_opt_style_shortcut(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Option<u16>>, CommandError> {
    let Some(raw) = map.get("shortcut") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(Some(None));
    }
    let chord: ShortcutKeyChord = serde_json::from_value(raw.clone())
        .map_err(|e| CommandError::BadRequest(format!("invalid `shortcut`: {e}")))?;
    let kcm = chord_to_word_kcm(&chord, current_key_platform()).ok_or_else(|| {
        CommandError::BadRequest("shortcut key chord is not supported by Word keymap".to_owned())
    })?;
    Ok(Some(Some(kcm)))
}

fn create_numbering_preset_for_style(
    session: &mut EditorSession,
    req: &StyleNumberingPresetReq,
    tx_opts: TransactionOptions,
) -> Result<StyleNumPr, CommandError> {
    let spec = MultilevelListSpec::preset(&req.preset_id).ok_or_else(|| {
        CommandError::BadRequest(format!("unknown numbering preset `{}`", req.preset_id))
    })?;
    let existing: BTreeSet<String> = list_numbering_definitions(session.package())
        .into_iter()
        .map(|d| d.num_id)
        .collect();
    session.apply_lifecycle_op(
        &LifecycleOp::DefineMultilevelList {
            spec,
            apply_to_paragraphs: Vec::new(),
            initial_level: req.ilvl,
        },
        tx_opts,
    )?;
    let num_id = list_numbering_definitions(session.package())
        .into_iter()
        .find(|d| !existing.contains(&d.num_id))
        .map(|d| d.num_id)
        .ok_or_else(|| {
            CommandError::InternalError("failed to resolve created numbering definition".to_owned())
        })?;
    Ok(StyleNumPr {
        num_id,
        ilvl: req.ilvl,
    })
}

fn exec_style_create(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = req_str(map, "styleId")?.to_owned();
    let name = opt_str(map, "name")?.unwrap_or(&style_id).to_owned();
    let kind = match opt_str(map, "kind")? {
        None => StyleKind::Paragraph,
        Some(raw) => parse_style_kind(raw)?,
    };
    let mut def = StyleDefinition::new(kind, style_id.clone(), name);
    def.based_on = opt_str(map, "basedOn")?.map(ToOwned::to_owned);
    def.next = opt_str(map, "next")?.map(ToOwned::to_owned);
    def.link = opt_str(map, "link")?.map(ToOwned::to_owned);
    def.ui_priority = opt_u32(map, "uiPriority")?;
    def.quick_style = opt_bool(map, "qFormat")?
        .or(opt_bool(map, "quickStyle")?)
        .unwrap_or(false);
    def.semi_hidden = opt_bool(map, "semiHidden")?.unwrap_or(false);
    def.unhide_when_used = opt_bool(map, "unhideWhenUsed")?.unwrap_or(false);
    if let Some(p_pr) = parse_opt_prop_list(map, "pPr", "p_pr")? {
        def.p_pr = p_pr;
    }
    if let Some(r_pr) = parse_opt_prop_list(map, "rPr", "r_pr")? {
        def.r_pr = r_pr;
    }
    if let Some(p_borders) = parse_opt_style_borders(map)? {
        def.p_borders = p_borders;
    }
    if let Some(p_tabs) = parse_opt_style_tabs(map)? {
        def.p_tabs = p_tabs;
    }
    if let Some(opt_num) = parse_opt_style_num_pr(map)? {
        def.p_num_pr = opt_num;
    }
    let preset_req = parse_opt_numbering_preset(map)?;
    let shortcut_req = parse_opt_style_shortcut(map)?;

    if preset_req.is_none() && shortcut_req.is_none() {
        session.apply_style_op(StyleOp::CreateStyle(def), TransactionOptions::interactive())?;
        return Ok((true, json!({})));
    }

    session.commit_multi_step_tx(|s| {
        let non_undo = TransactionOptions {
            records_history: false,
            ..TransactionOptions::interactive()
        };
        if let Some(ref req) = preset_req {
            def.p_num_pr = Some(create_numbering_preset_for_style(s, req, non_undo.clone())?);
        }
        s.apply_style_op(StyleOp::CreateStyle(def), non_undo.clone())?;
        if let Some(kcm_opt) = shortcut_req {
            s.apply_style_op(
                StyleOp::SetStyleShortcut {
                    style_id: style_id.clone(),
                    kcm_primary: kcm_opt,
                },
                non_undo,
            )?;
        }
        Ok(())
    })?;
    Ok((true, json!({})))
}

fn exec_style_modify(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = req_str(map, "styleId")?.to_owned();
    let mut patch = StylePatch {
        name: opt_str(map, "name")?.map(ToOwned::to_owned),
        based_on: parse_double_opt_str(map, "basedOn")?,
        next: parse_double_opt_str(map, "next")?,
        link: parse_double_opt_str(map, "link")?,
        ui_priority: if map.contains_key("uiPriority") {
            Some(opt_u32(map, "uiPriority")?)
        } else {
            None
        },
        quick_style: opt_bool(map, "qFormat")?.or(opt_bool(map, "quickStyle")?),
        semi_hidden: opt_bool(map, "semiHidden")?,
        unhide_when_used: opt_bool(map, "unhideWhenUsed")?,
        p_pr: parse_opt_prop_list(map, "pPr", "p_pr")?,
        r_pr: parse_opt_prop_list(map, "rPr", "r_pr")?,
        p_borders: parse_opt_style_borders(map)?,
        p_tabs: parse_opt_style_tabs(map)?,
        p_num_pr: parse_opt_style_num_pr(map)?,
    };
    let preset_req = parse_opt_numbering_preset(map)?;
    let shortcut_req = parse_opt_style_shortcut(map)?;

    if preset_req.is_none() && shortcut_req.is_none() {
        session.apply_style_op(
            StyleOp::ModifyStyle { style_id, patch },
            TransactionOptions::interactive(),
        )?;
        return Ok((true, json!({})));
    }

    session.commit_multi_step_tx(|s| {
        let non_undo = TransactionOptions {
            records_history: false,
            ..TransactionOptions::interactive()
        };
        if let Some(ref req) = preset_req {
            patch.p_num_pr = Some(Some(create_numbering_preset_for_style(
                s,
                req,
                non_undo.clone(),
            )?));
        }
        s.apply_style_op(
            StyleOp::ModifyStyle {
                style_id: style_id.clone(),
                patch,
            },
            non_undo.clone(),
        )?;
        if let Some(kcm_opt) = shortcut_req {
            s.apply_style_op(
                StyleOp::SetStyleShortcut {
                    style_id: style_id.clone(),
                    kcm_primary: kcm_opt,
                },
                non_undo,
            )?;
        }
        Ok(())
    })?;
    Ok((true, json!({})))
}

fn exec_style_delete(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = req_str(map, "styleId")?.to_owned();
    session.apply_style_op(
        StyleOp::DeleteStyle { style_id },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_style_rename(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = req_str(map, "styleId")?.to_owned();
    let new_name = req_str(map, "newName")?.to_owned();
    let new_style_id = opt_str(map, "newStyleId")?.map(ToOwned::to_owned);
    session.apply_style_op(
        StyleOp::RenameStyle {
            style_id,
            new_name,
            new_style_id,
        },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn parse_table_style_region(raw: &str) -> Result<TableStyleRegion, CommandError> {
    if let Some(wml) = TableStyleRegion::from_wml_str(raw) {
        return Ok(wml);
    }
    serde_json::from_value(Value::String(raw.to_owned()))
        .map_err(|e| CommandError::BadRequest(format!("invalid table style region: {e}")))
}

fn parse_cell_vertical_align(raw: &str) -> Result<TableCellVerticalAlignment, CommandError> {
    match raw {
        "top" => Ok(TableCellVerticalAlignment::Top),
        "center" => Ok(TableCellVerticalAlignment::Center),
        "bottom" => Ok(TableCellVerticalAlignment::Bottom),
        other => Err(CommandError::BadRequest(format!(
            "unsupported cellVerticalAlign `{other}`"
        ))),
    }
}

fn parse_opt_cell_vertical_align(
    obj: &serde_json::Map<String, Value>,
) -> Result<Option<Option<TableCellVerticalAlignment>>, CommandError> {
    match obj.get("cellVerticalAlign") {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => {
            if s.trim().is_empty() {
                Ok(Some(None))
            } else {
                Ok(Some(Some(parse_cell_vertical_align(s)?)))
            }
        }
        Some(_) => Err(CommandError::BadRequest(
            "`cellVerticalAlign` must be a string or null".to_owned(),
        )),
    }
}

fn parse_opt_border_writes(
    obj: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<TableBorderWrite>>, CommandError> {
    let Some(raw) = obj.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let parsed: Vec<TableBorderWrite> = serde_json::from_value(raw.clone())
        .map_err(|e| CommandError::BadRequest(format!("invalid {key}: {e}")))?;
    Ok(Some(parsed))
}

fn exec_style_modify_table_style(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = req_str(map, "styleId")?.to_owned();
    let patch_obj = map.get("patch").and_then(|v| v.as_object()).unwrap_or(map);
    let mut patch = TableStylePatch::default();
    if let Some(region_str) = opt_str(patch_obj, "region")? {
        patch.region = Some(parse_table_style_region(region_str)?);
    }
    if let Some(rm) = opt_bool(patch_obj, "removeRegion")? {
        patch.remove_region = rm;
    }
    if patch_obj.contains_key("rowBandSize") {
        patch.row_band_size = Some(opt_u32(patch_obj, "rowBandSize")?);
    }
    if patch_obj.contains_key("colBandSize") {
        patch.col_band_size = Some(opt_u32(patch_obj, "colBandSize")?);
    }
    patch.tbl_borders = parse_opt_border_writes(patch_obj, "tblBorders")?;
    patch.tc_borders = parse_opt_border_writes(patch_obj, "tcBorders")?;
    patch.cell_fill_hex = parse_double_opt_str(patch_obj, "cellFillHex")?;
    patch.tbl_fill_hex = parse_double_opt_str(patch_obj, "tblFillHex")?;
    patch.cell_vertical_align = parse_opt_cell_vertical_align(patch_obj)?;
    patch.p_pr = parse_opt_prop_list(patch_obj, "pPr", "p_pr")?;
    patch.r_pr = parse_opt_prop_list(patch_obj, "rPr", "r_pr")?;
    patch.tbl_pr = parse_opt_prop_list(patch_obj, "tblPr", "tbl_pr")?;
    patch.tr_pr = parse_opt_prop_list(patch_obj, "trPr", "tr_pr")?;
    patch.tc_pr = parse_opt_prop_list(patch_obj, "tcPr", "tc_pr")?;

    session.apply_style_op(
        StyleOp::ModifyTableStyle { style_id, patch },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn validate_table_style_id_param(raw: &str, field: &str) -> Result<String, CommandError> {
    if raw.is_empty() || raw.len() > MAX_STYLE_ID_LEN || !is_xml_safe(raw) {
        return Err(CommandError::BadRequest(format!(
            "invalid `{field}` parameter"
        )));
    }
    Ok(raw.to_owned())
}

fn normalize_optional_fill_hex(raw: Option<&str>) -> Result<Option<String>, CommandError> {
    let Some(val) = raw else {
        return Ok(None);
    };
    let trimmed = val.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("clear")
        || trimmed.eq_ignore_ascii_case("auto")
    {
        return Ok(None);
    }
    Ok(Some(validate_hex_rgb(trimmed)?))
}

fn upsert_shd_in_props(props: &mut Vec<OoxmlProperty>, fill_hex: Option<String>) {
    if let Some(hex) = fill_hex {
        remove_props(props, &["shd"]);
        props.push(OoxmlProperty::with_attrs(
            "shd",
            [("val", "clear"), ("color", "auto"), ("fill", hex.as_str())],
        ));
    }
}

fn upsert_band_size_in_props(
    props: &mut Vec<OoxmlProperty>,
    local_name: &str,
    size: Option<u32>,
) -> Result<(), CommandError> {
    let Some(val) = size else {
        return Ok(());
    };
    if val == 0 || val > 64 {
        return Err(CommandError::BadRequest(format!(
            "`{local_name}` must be within 1..=64"
        )));
    }
    remove_props(props, &[local_name]);
    props.push(OoxmlProperty::val(local_name, val.to_string()));
    Ok(())
}

fn parse_table_conditional_item(item: &Value) -> Result<TableStyleConditional, CommandError> {
    let obj = item.as_object().ok_or_else(|| {
        CommandError::BadRequest("conditional entry must be a JSON object".to_owned())
    })?;
    let region_str = opt_str(obj, "region")?
        .or(opt_str(obj, "type")?)
        .ok_or_else(|| CommandError::BadRequest("conditional entry missing `region`".to_owned()))?;
    let region = parse_table_style_region(region_str)?;

    let p_pr = parse_opt_prop_list(obj, "pPr", "p_pr")?.unwrap_or_default();
    let r_pr = parse_opt_prop_list(obj, "rPr", "r_pr")?.unwrap_or_default();
    let mut tbl_pr = parse_opt_prop_list(obj, "tblPr", "tbl_pr")?.unwrap_or_default();
    let tr_pr = parse_opt_prop_list(obj, "trPr", "tr_pr")?.unwrap_or_default();
    let mut tc_pr = parse_opt_prop_list(obj, "tcPr", "tc_pr")?.unwrap_or_default();
    let tbl_borders = parse_opt_border_writes(obj, "tblBorders")?.unwrap_or_default();
    let tc_borders = parse_opt_border_writes(obj, "tcBorders")?.unwrap_or_default();

    let cell_fill = normalize_optional_fill_hex(opt_str(obj, "cellFillHex")?)?;
    let tbl_fill = normalize_optional_fill_hex(opt_str(obj, "tblFillHex")?)?;
    upsert_shd_in_props(&mut tc_pr, cell_fill);
    upsert_shd_in_props(&mut tbl_pr, tbl_fill);

    if let Some(Some(valign)) = parse_opt_cell_vertical_align(obj)? {
        remove_props(&mut tc_pr, &["vAlign"]);
        tc_pr.push(OoxmlProperty::val("vAlign", valign.as_wml_str()));
    }

    Ok(TableStyleConditional {
        region,
        p_pr,
        r_pr,
        tbl_pr,
        tbl_borders,
        tr_pr,
        tc_pr,
        tc_borders,
    })
}

fn parse_table_conditionals_array(
    map: &serde_json::Map<String, Value>,
) -> Result<Vec<TableStyleConditional>, CommandError> {
    let Some(raw) = map.get("conditionals") else {
        return Ok(Vec::new());
    };
    if raw.is_null() {
        return Ok(Vec::new());
    }
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`conditionals` must be an array".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    let mut seen = BTreeSet::new();
    for item in arr {
        let cond = parse_table_conditional_item(item)?;
        if !seen.insert(cond.region.as_wml_str()) {
            return Err(CommandError::BadRequest(format!(
                "duplicate conditional region `{}`",
                cond.region.as_wml_str()
            )));
        }
        out.push(cond);
    }
    Ok(out)
}

fn exec_style_create_table_style(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = validate_table_style_id_param(req_str(map, "styleId")?, "styleId")?;
    let name = opt_str(map, "name")?.unwrap_or(&style_id).to_owned();
    let mut def = StyleDefinition::new(StyleKind::Table, style_id.clone(), name);
    def.is_custom = true;
    def.based_on = opt_str(map, "basedOn")?
        .map(|s| validate_table_style_id_param(s, "basedOn"))
        .transpose()?;
    def.ui_priority = opt_u32(map, "uiPriority")?;
    def.quick_style = opt_bool(map, "qFormat")?
        .or(opt_bool(map, "quickStyle")?)
        .unwrap_or(true);
    def.semi_hidden = opt_bool(map, "semiHidden")?.unwrap_or(false);
    def.unhide_when_used = opt_bool(map, "unhideWhenUsed")?.unwrap_or(true);

    def.p_pr = parse_opt_prop_list(map, "pPr", "p_pr")?.unwrap_or_default();
    def.r_pr = parse_opt_prop_list(map, "rPr", "r_pr")?.unwrap_or_default();
    def.tbl_pr = parse_opt_prop_list(map, "tblPr", "tbl_pr")?.unwrap_or_default();
    def.tr_pr = parse_opt_prop_list(map, "trPr", "tr_pr")?.unwrap_or_default();
    def.tc_pr = parse_opt_prop_list(map, "tcPr", "tc_pr")?.unwrap_or_default();
    def.tbl_borders = parse_opt_border_writes(map, "tblBorders")?.unwrap_or_default();
    def.tc_borders = parse_opt_border_writes(map, "tcBorders")?.unwrap_or_default();

    upsert_band_size_in_props(
        &mut def.tbl_pr,
        "tblStyleRowBandSize",
        opt_u32(map, "rowBandSize")?,
    )?;
    upsert_band_size_in_props(
        &mut def.tbl_pr,
        "tblStyleColBandSize",
        opt_u32(map, "colBandSize")?,
    )?;
    let cell_fill = normalize_optional_fill_hex(opt_str(map, "cellFillHex")?)?;
    let tbl_fill = normalize_optional_fill_hex(opt_str(map, "tblFillHex")?)?;
    upsert_shd_in_props(&mut def.tc_pr, cell_fill);
    upsert_shd_in_props(&mut def.tbl_pr, tbl_fill);
    if let Some(Some(valign)) = parse_opt_cell_vertical_align(map)? {
        remove_props(&mut def.tc_pr, &["vAlign"]);
        def.tc_pr
            .push(OoxmlProperty::val("vAlign", valign.as_wml_str()));
    }
    def.tbl_style_pr = parse_table_conditionals_array(map)?;

    session.apply_style_op(StyleOp::CreateStyle(def), TransactionOptions::interactive())?;
    Ok((true, json!({ "styleId": style_id })))
}

fn exec_style_duplicate_table_style(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let source_id = validate_table_style_id_param(req_str(map, "sourceStyleId")?, "sourceStyleId")?;
    let new_id = validate_table_style_id_param(req_str(map, "newStyleId")?, "newStyleId")?;
    let source = get_style(session.package(), &source_id).ok_or_else(|| {
        CommandError::BadRequest(format!("table style `{source_id}` does not exist"))
    })?;
    if source.kind != StyleKind::Table {
        return Err(CommandError::BadRequest(format!(
            "style `{source_id}` is not a table style"
        )));
    }
    let default_name = format!("{} Copy", source.name);
    let new_name = opt_str(map, "newName")?.unwrap_or(&default_name);
    if new_name.trim().is_empty() || !is_xml_safe(new_name) {
        return Err(CommandError::BadRequest(
            "invalid `newName` parameter".to_owned(),
        ));
    }

    let mut cloned = source;
    cloned.style_id = new_id.clone();
    cloned.name = new_name.to_owned();
    cloned.is_default = false;
    cloned.is_custom = true;
    session.apply_style_op(
        StyleOp::CreateStyle(cloned),
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "styleId": new_id })))
}

fn merge_ooxml_props(base: &[OoxmlProperty], overlay: &[OoxmlProperty]) -> Vec<OoxmlProperty> {
    let mut merged = base.to_vec();
    for prop in overlay {
        merged.retain(|existing| existing.local_name != prop.local_name);
        merged.push(prop.clone());
    }
    merged
}

fn extract_selection_run_direct_props(
    session: &EditorSession,
    story: &StoryScope,
    ordered: &crate::selection::OrderedSelection,
    para: &OoxmlElement,
) -> Vec<OoxmlProperty> {
    let mut direct_r = if session.selection().is_collapsed() {
        session
            .pending_run_props()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| {
                let off = session.projected_to_final_caret(
                    story,
                    ordered.start.paragraph_id,
                    u32_to_usize(ordered.start.utf16_offset),
                );
                extract_run_d8_props_at_offset(para, off)
            })
    } else if let Ok(ranges) = selected_run_ranges(session, story, ordered)
        && let Some((pid, fs, fe)) = ranges.first()
        && *pid == ordered.start.paragraph_id
        && let Some(run) = overlapping_run_elements(para, *fs, *fe).first()
    {
        extract_run_elem_d8_props(run)
    } else {
        let off = session.projected_to_final_caret(
            story,
            ordered.start.paragraph_id,
            u32_to_usize(ordered.start.utf16_offset),
        );
        extract_run_d8_props_at_offset(para, off)
    };
    remove_props(&mut direct_r, &["rStyle"]);
    direct_r
}

fn exec_style_update_from_selection(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let (target_id, direct_p, direct_r) = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        let para = find_element_in_part(part, ordered.start.paragraph_id)
            .ok_or_else(|| CommandError::BadRequest("selection paragraph missing".to_owned()))?;
        let explicit = opt_str(map, "styleId")?.map(ToOwned::to_owned);
        let inferred = find_child_wml(para, "pPr")
            .and_then(|ppr| find_child_wml(ppr, "pStyle"))
            .and_then(|ps| ps.wml_attr("val"))
            .unwrap_or("Normal")
            .to_owned();
        let style_id = explicit.unwrap_or(inferred);
        let validated = validate_table_style_id_param(&style_id, "styleId")?;
        let mut p_props = extract_paragraph_d8(para);
        remove_props(&mut p_props, &["pStyle"]);
        let r_props = extract_selection_run_direct_props(session, &story, &ordered, para);
        (validated, p_props, r_props)
    };

    let def = get_style(session.package(), &target_id)
        .ok_or_else(|| CommandError::BadRequest(format!("style `{target_id}` does not exist")))?;
    if !matches!(def.kind, StyleKind::Paragraph | StyleKind::Character) {
        return Err(CommandError::BadRequest(format!(
            "style `{target_id}` cannot be updated from text selection"
        )));
    }
    let next_r = (!direct_r.is_empty()).then(|| merge_ooxml_props(&def.r_pr, &direct_r));
    let next_p = (def.kind == StyleKind::Paragraph && !direct_p.is_empty())
        .then(|| merge_ooxml_props(&def.p_pr, &direct_p));
    if next_r.is_none() && next_p.is_none() {
        return Ok((false, json!({ "styleId": target_id, "updated": false })));
    }

    let patch = StylePatch {
        p_pr: next_p,
        r_pr: next_r,
        ..StylePatch::default()
    };
    session.apply_style_op(
        StyleOp::ModifyStyle {
            style_id: target_id.clone(),
            patch,
        },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "styleId": target_id, "updated": true })))
}

fn paragraph_uses_style(
    para: &OoxmlElement,
    style_id: &str,
    kind: StyleKind,
    default_para_id: &str,
) -> bool {
    match kind {
        StyleKind::Character => {
            let mark_hit = find_child_wml(para, "pPr")
                .and_then(|ppr| find_child_wml(ppr, "rPr"))
                .and_then(|rpr| find_child_wml(rpr, "rStyle"))
                .and_then(|rs| rs.wml_attr("val"))
                == Some(style_id);
            if mark_hit {
                return true;
            }
            para.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| {
                    e.is_wml("r")
                        && find_child_wml(e, "rPr")
                            .and_then(|rpr| find_child_wml(rpr, "rStyle"))
                            .and_then(|rs| rs.wml_attr("val"))
                            == Some(style_id)
                })
        }
        StyleKind::Paragraph => {
            let explicit = find_child_wml(para, "pPr")
                .and_then(|ppr| find_child_wml(ppr, "pStyle"))
                .and_then(|ps| ps.wml_attr("val"));
            explicit.unwrap_or(default_para_id) == style_id
        }
        StyleKind::Table | StyleKind::Numbering => false,
    }
}

fn exec_style_select_all_instances(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = validate_table_style_id_param(req_str(map, "styleId")?, "styleId")?;
    let def_kind = if let Some(def) = get_style(session.package(), &style_id) {
        def.kind
    } else if style_id == "DefaultParagraphFont" {
        StyleKind::Character
    } else if style_id == "Normal" {
        StyleKind::Paragraph
    } else {
        return Err(CommandError::BadRequest(format!(
            "style `{style_id}` does not exist"
        )));
    };
    let default_para_id = list_styles(session.package())
        .into_iter()
        .find(|s| s.kind == StyleKind::Paragraph && s.is_default)
        .map_or_else(|| "Normal".to_owned(), |s| s.style_id);

    let main_part = session.package().main_part();
    let main_part_id = session.package().main_part_id().clone();
    let all_paras = collect_story_paragraphs(main_part);
    let mut matched = Vec::new();
    let mut first_end_utf16 = 0u32;
    for pid in all_paras {
        let Some(para) = find_element_in_part(main_part, pid) else {
            continue;
        };
        if paragraph_uses_style(para, &style_id, def_kind, &default_para_id) {
            if matched.is_empty() {
                let proj_len = session.project_paragraph_text(para).encode_utf16().count();
                first_end_utf16 = usize_to_u32(proj_len)?;
            }
            matched.push(pid);
        }
    }

    if let Some(&first_pid) = matched.first() {
        let sel = DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: main_part_id.clone(),
                paragraph_id: first_pid,
                utf16_offset: 0,
            },
            CaretPosition {
                part_id: main_part_id,
                paragraph_id: first_pid,
                utf16_offset: first_end_utf16,
            },
        )?;
        session.set_selection(sel)?;
    }

    let raw_ids: Vec<u64> = matched.iter().map(|id| id.0).collect();
    Ok((
        false,
        json!({
            "styleId": style_id,
            "count": raw_ids.len(),
            "paragraphIds": raw_ids,
        }),
    ))
}

fn find_body_wml(part: &OoxmlPart) -> Option<&OoxmlElement> {
    part.root
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("body")))
        .map(std::ops::Deref::deref)
}

fn collect_mid_section_owners(part: &OoxmlPart) -> Vec<(NodeId, &OoxmlElement)> {
    fn walk<'a>(elem: &'a OoxmlElement, in_table: bool, out: &mut Vec<(NodeId, &'a OoxmlElement)>) {
        if elem.kind == NodeKind::Drawing || elem.is_wml("txbxContent") {
            return;
        }
        let next_in_table = in_table || elem.kind == NodeKind::Table;
        if elem.kind == NodeKind::Paragraph {
            if !in_table
                && let Some(ppr) = find_child_wml(elem, "pPr")
                && let Some(sect) = find_child_wml(ppr, "sectPr")
            {
                out.push((elem.id, sect));
            }
            return;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element() {
                walk(ce, next_in_table, out);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(body) = find_body_wml(part) {
        walk(body, false, &mut out);
    }
    out
}

pub(crate) fn resolve_section_index_and_elem(
    part: &OoxmlPart,
    anchor_pid: Option<NodeId>,
) -> (usize, Option<&OoxmlElement>) {
    let mids = collect_mid_section_owners(part);
    let body_trailing = find_body_wml(part).and_then(|b| find_child_wml(b, "sectPr"));
    let Some(anchor) = anchor_pid else {
        return (mids.len(), body_trailing);
    };
    let mut seen_anchor = false;
    fn find_owner_idx(
        elem: &OoxmlElement,
        anchor: NodeId,
        in_table: bool,
        mid_idx: &mut usize,
        seen: &mut bool,
    ) -> Option<usize> {
        if elem.kind == NodeKind::Drawing || elem.is_wml("txbxContent") {
            return None;
        }
        if elem.id == anchor {
            *seen = true;
        }
        let next_in_table = in_table || elem.kind == NodeKind::Table;
        if elem.kind == NodeKind::Paragraph {
            if !*seen {
                for child in &elem.children {
                    if let Some(ce) = child.as_element()
                        && let Some(hit) = find_owner_idx(ce, anchor, next_in_table, mid_idx, seen)
                    {
                        return Some(hit);
                    }
                }
            }
            if !in_table
                && find_child_wml(elem, "pPr")
                    .and_then(|ppr| find_child_wml(ppr, "sectPr"))
                    .is_some()
            {
                let cur = *mid_idx;
                *mid_idx += 1;
                if *seen {
                    return Some(cur);
                }
            }
            return None;
        }
        for child in &elem.children {
            if let Some(ce) = child.as_element()
                && let Some(hit) = find_owner_idx(ce, anchor, next_in_table, mid_idx, seen)
            {
                return Some(hit);
            }
        }
        None
    }

    let mut mid_idx = 0usize;
    let found_idx = find_body_wml(part)
        .and_then(|body| find_owner_idx(body, anchor, false, &mut mid_idx, &mut seen_anchor));
    match found_idx {
        Some(idx) => (idx, mids.get(idx).map(|&(_, e)| e)),
        None => (mids.len(), body_trailing),
    }
}

fn attr_i32(elem: Option<&OoxmlElement>, attr: &str, default: i32) -> i32 {
    elem.and_then(|e| e.wml_attr(attr))
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(default)
}

fn flag_enabled(elem: Option<&OoxmlElement>) -> bool {
    elem.is_some_and(|e| {
        e.wml_attr("val")
            .is_none_or(|v| !matches!(v, "0" | "false" | "off"))
    })
}

fn settings_mirror_margins_enabled(session: &EditorSession) -> bool {
    let Some(sid) = settings_part_id(session.package()) else {
        return false;
    };
    let Some(part) = session.package().part(&sid) else {
        return false;
    };
    flag_enabled(find_child_wml(&part.root, "mirrorMargins"))
}

fn resolved_section_summary_json(session: &EditorSession) -> Value {
    let main = session.package().main_part();
    let (sec_idx, sect) = resolve_section_index_and_elem(main, body_anchor_paragraph(session));
    let pg_sz = sect.and_then(|s| find_child_wml(s, "pgSz"));
    let pg_mar = sect.and_then(|s| find_child_wml(s, "pgMar"));
    let cols = sect.and_then(|s| find_child_wml(s, "cols"));
    let v_align = sect.and_then(|s| find_child_wml(s, "vAlign"));
    let title_pg = sect.and_then(|s| find_child_wml(s, "titlePg"));

    let page_w = attr_i32(pg_sz, "w", 12_240);
    let page_h = attr_i32(pg_sz, "h", 15_840);
    let orient = pg_sz
        .and_then(|e| e.wml_attr("orient"))
        .unwrap_or(if page_w > page_h {
            "landscape"
        } else {
            "portrait"
        });
    let margin_top = attr_i32(pg_mar, "top", 1_440);
    let margin_right = attr_i32(pg_mar, "right", 1_440);
    let margin_bottom = attr_i32(pg_mar, "bottom", 1_440);
    let margin_left = attr_i32(pg_mar, "left", 1_440);
    let gutter = attr_i32(pg_mar, "gutter", 0);
    let col_num = attr_i32(cols, "num", 1).clamp(1, 45) as u16;
    let col_space = attr_i32(cols, "space", 720);
    let col_sep = cols
        .and_then(|e| e.wml_attr("sep"))
        .is_some_and(|v| !matches!(v, "0" | "false"));
    let v_align_str = v_align.and_then(|e| e.wml_attr("val")).unwrap_or("top");
    let diff_first = flag_enabled(title_pg);
    let mirror = settings_mirror_margins_enabled(session);
    let matching = SECTION_PAGE_PRESETS.iter().find(|p| {
        p.page_width_twips == page_w
            && p.page_height_twips == page_h
            && p.orientation.as_wml_str() == orient
            && p.margin_top_twips == margin_top
            && p.margin_right_twips == margin_right
            && p.margin_bottom_twips == margin_bottom
            && p.margin_left_twips == margin_left
            && p.gutter_twips == gutter
            && p.columns == col_num
            && p.column_separator == col_sep
            && p.different_first_page == diff_first
            && p.mirror_margins == mirror
    });

    json!({
        "sectionIndex": sec_idx,
        "pageWidthTwips": page_w,
        "pageHeightTwips": page_h,
        "orientation": orient,
        "marginTopTwips": margin_top,
        "marginRightTwips": margin_right,
        "marginBottomTwips": margin_bottom,
        "marginLeftTwips": margin_left,
        "gutterTwips": gutter,
        "columns": col_num,
        "columnSpaceTwips": col_space,
        "columnSeparator": col_sep,
        "verticalAlign": v_align_str,
        "differentFirstPage": diff_first,
        "mirrorMargins": mirror,
        "matchingPresetId": matching.map(|p| p.id),
    })
}

fn exec_section_list_presets(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    let presets = serde_json::to_value(SECTION_PAGE_PRESETS)
        .map_err(|e| CommandError::InternalError(format!("preset serialization error: {e}")))?;
    let current = resolved_section_summary_json(session);
    Ok((
        false,
        json!({ "presets": presets, "currentSection": current }),
    ))
}

fn parse_section_break_type_opt(raw: Option<&str>) -> Result<SectionBreakType, CommandError> {
    match raw.unwrap_or("nextPage") {
        "nextPage" => Ok(SectionBreakType::NextPage),
        "evenPage" => Ok(SectionBreakType::EvenPage),
        "oddPage" => Ok(SectionBreakType::OddPage),
        "continuous" => Ok(SectionBreakType::Continuous),
        other => Err(CommandError::BadRequest(format!(
            "unsupported breakType `{other}`"
        ))),
    }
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

fn apply_section_preset_in_store(
    store: &mut TreePackageStore,
    plan: ApplyPresetPlan,
    sel_mark: SelectionMark,
) -> Result<(Option<NodeId>, Option<SelectionMark>), CommandError> {
    let mut final_anchor = plan.anchor_pid;
    let mut new_tail = None;
    let mut sel_after = Some(sel_mark);

    if plan.insert_break {
        let mut ops = plan.delete_ops;
        ops.push(TreeDocOp::SplitParagraph {
            paragraph_id: plan.head_id,
            offset: plan.final_split_off,
            tail_style_id: None,
        });
        let change =
            store.transact_story(StoryScope::Body, ops, TransactionOptions::interactive())?;
        let tail_id = find_new_tail_paragraph_in_part(
            store.package().main_part(),
            &change.created_nodes,
            plan.head_id,
        );
        let mark_para = if plan.already_has_sect {
            tail_id
        } else {
            plan.head_id
        };
        store.transact_story(
            StoryScope::Body,
            [TreeDocOp::SetSectionMark {
                paragraph_id: mark_para,
                break_type: Some(plan.break_type),
            }],
            TransactionOptions::interactive(),
        )?;
        final_anchor = Some(tail_id);
        new_tail = Some(tail_id);
        sel_after = Some(SelectionMark {
            paragraph_id: tail_id,
            start: 0,
            end: 0,
        });
    }

    let setup = plan.preset.to_page_setup_spec(final_anchor);
    store.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetSectionPageSetup(Box::new(setup))],
        TransactionOptions::interactive(),
    )?;
    let sec_idx = if plan.whole_doc && !plan.insert_break {
        None
    } else {
        Some(resolve_section_index_and_elem(store.package().main_part(), final_anchor).0)
    };
    store.apply_lifecycle_op(
        &LifecycleOp::SetSectionFurnitureOptions {
            even_and_odd_headers: None,
            different_first_page: Some(plan.preset.different_first_page),
            section_index: sec_idx,
        },
        TransactionOptions::interactive(),
    )?;
    store.apply_lifecycle_op(
        &LifecycleOp::SetMirrorMargins(plan.preset.mirror_margins),
        TransactionOptions::interactive(),
    )?;
    Ok((new_tail, sel_after))
}

fn exec_section_apply_preset(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    ensure_selection_editable(session)?;
    let raw_id = req_str(map, "presetId")?;
    let preset = find_section_page_preset(raw_id)
        .ok_or_else(|| CommandError::BadRequest(format!("unknown section preset `{raw_id}`")))?;
    let insert_break = opt_bool(map, "insertBreak")?.unwrap_or(false);
    let break_type = parse_section_break_type_opt(opt_str(map, "breakType")?)?;
    let whole_doc = opt_bool(map, "wholeDocument")?.unwrap_or(false);

    if insert_break && !matches!(session.selection().story(), StoryScope::Body) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.bodyOnlySectionBreak"),
        )));
    }

    let ordered = session.ordered_selection();
    let head_id = ordered.start.paragraph_id;
    let final_split_off = session.projected_to_final_caret(
        &StoryScope::Body,
        head_id,
        u32_to_usize(ordered.start.utf16_offset),
    );
    let already_has_sect = find_element_in_part(session.package().main_part(), head_id)
        .is_some_and(paragraph_has_sect_pr);
    let delete_ops = if insert_break && !session.selection().is_collapsed() {
        session.build_delete_selection_ops(&StoryScope::Body, &ordered)?
    } else {
        Vec::new()
    };
    let anchor_pid = if insert_break || whole_doc {
        None
    } else {
        body_anchor_paragraph(session)
    };
    let sel_mark = session.final_selection_mark();
    let plan = ApplyPresetPlan {
        preset,
        insert_break,
        break_type,
        whole_doc,
        head_id,
        final_split_off,
        already_has_sect,
        delete_ops,
        anchor_pid,
    };

    let tail_opt = session.with_atomic_package_undo(StoryScope::Body, Some(sel_mark), |store| {
        apply_section_preset_in_store(store, plan, sel_mark)
    })?;
    if let Some(tail_id) = tail_opt {
        let part_id = session.package().main_part_id().clone();
        session.set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: tail_id,
                utf16_offset: 0,
            },
        ))?;
    }

    Ok((
        true,
        json!({
            "presetId": preset.id,
            "insertBreak": insert_break,
            "caretParagraphId": tail_opt.map(|id| id.0),
        }),
    ))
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

fn resolve_preset_param<'a>(
    map: &'a serde_json::Map<String, Value>,
    keys: &[&str],
) -> Result<Option<&'a str>, CommandError> {
    for k in keys {
        if let Some(val) = opt_str(map, k)? {
            return Ok(Some(val));
        }
    }
    Ok(None)
}

fn require_theme_preset(raw: &str) -> Result<&'static ThemePresetInfo, CommandError> {
    find_theme_preset(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unknown theme preset `{raw}`")))
}

fn exec_design_apply_theme(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw = resolve_preset_param(map, &["theme", "preset", "name"])?
        .ok_or_else(|| CommandError::BadRequest("missing `theme` parameter".to_owned()))?;
    let preset = require_theme_preset(raw)?;
    let op = LifecycleOp::ApplyTheme {
        name: Some(preset.id.to_owned()),
        colors: Some(Box::new(preset.to_color_spec())),
        fonts: Some(Box::new(preset.to_font_spec())),
    };
    session.apply_lifecycle_op(&op, TransactionOptions::interactive())?;
    Ok((
        true,
        json!({
            "theme": preset.id,
            "colorScheme": preset.id,
            "fontScheme": preset.id,
        }),
    ))
}

fn parse_custom_color_scheme(
    map: &serde_json::Map<String, Value>,
    fallback_name: &str,
) -> Result<ThemeColorSchemeSpec, CommandError> {
    let base = THEME_PRESETS[0].to_color_spec();
    let get_hex = |key: &str, default_val: &str| -> Result<String, CommandError> {
        Ok(opt_str(map, key)?.unwrap_or(default_val).to_owned())
    };
    Ok(ThemeColorSchemeSpec {
        name: opt_str(map, "name")?.unwrap_or(fallback_name).to_owned(),
        dk1: get_hex("dk1", &base.dk1)?,
        lt1: get_hex("lt1", &base.lt1)?,
        dk2: get_hex("dk2", &base.dk2)?,
        lt2: get_hex("lt2", &base.lt2)?,
        accent1: get_hex("accent1", &base.accent1)?,
        accent2: get_hex("accent2", &base.accent2)?,
        accent3: get_hex("accent3", &base.accent3)?,
        accent4: get_hex("accent4", &base.accent4)?,
        accent5: get_hex("accent5", &base.accent5)?,
        accent6: get_hex("accent6", &base.accent6)?,
        hlink: get_hex("hlink", &base.hlink)?,
        fol_hlink: get_hex("folHlink", &base.fol_hlink)?,
    })
}

fn exec_design_apply_color_scheme(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let colors = if map.contains_key("accent1") || map.contains_key("dk1") {
        let name = opt_str(map, "name")?.unwrap_or("Custom");
        parse_custom_color_scheme(map, name)?
    } else {
        let raw = resolve_preset_param(map, &["scheme", "colorScheme", "preset", "name"])?
            .ok_or_else(|| CommandError::BadRequest("missing `scheme` parameter".to_owned()))?;
        require_theme_preset(raw)?.to_color_spec()
    };
    let scheme_name = colors.name.clone();
    let op = LifecycleOp::ApplyTheme {
        name: None,
        colors: Some(Box::new(colors)),
        fonts: None,
    };
    session.apply_lifecycle_op(&op, TransactionOptions::interactive())?;
    Ok((true, json!({ "colorScheme": scheme_name })))
}

fn exec_design_apply_font_scheme(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let fonts = if map.contains_key("majorLatin") || map.contains_key("minorLatin") {
        let major_latin = req_str(map, "majorLatin")?.to_owned();
        let minor_latin = req_str(map, "minorLatin")?.to_owned();
        ThemeFontSchemeSpec {
            name: opt_str(map, "name")?.unwrap_or("Custom").to_owned(),
            major_latin,
            minor_latin,
            major_east_asia: opt_str(map, "majorEastAsia")?.map(ToOwned::to_owned),
            minor_east_asia: opt_str(map, "minorEastAsia")?.map(ToOwned::to_owned),
            major_cs: opt_str(map, "majorCs")?.map(ToOwned::to_owned),
            minor_cs: opt_str(map, "minorCs")?.map(ToOwned::to_owned),
        }
    } else {
        let raw = resolve_preset_param(map, &["scheme", "fontScheme", "preset", "name"])?
            .ok_or_else(|| CommandError::BadRequest("missing `scheme` parameter".to_owned()))?;
        require_theme_preset(raw)?.to_font_spec()
    };
    let scheme_name = fonts.name.clone();
    let op = LifecycleOp::ApplyTheme {
        name: None,
        colors: None,
        fonts: Some(Box::new(fonts)),
    };
    session.apply_lifecycle_op(&op, TransactionOptions::interactive())?;
    Ok((true, json!({ "fontScheme": scheme_name })))
}

fn parse_style_kind(raw: &str) -> Result<StyleKind, CommandError> {
    match raw {
        "paragraph" => Ok(StyleKind::Paragraph),
        "character" => Ok(StyleKind::Character),
        "table" => Ok(StyleKind::Table),
        "numbering" => Ok(StyleKind::Numbering),
        other => Err(CommandError::BadRequest(format!(
            "unsupported style kind `{other}`"
        ))),
    }
}

fn parse_opt_prop_list(
    map: &serde_json::Map<String, Value>,
    primary: &str,
    alt: &str,
) -> Result<Option<Vec<OoxmlProperty>>, CommandError> {
    let Some(raw) = map.get(primary).or_else(|| map.get(alt)) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let props: Vec<OoxmlProperty> = serde_json::from_value(raw.clone())
        .map_err(|e| CommandError::BadRequest(format!("invalid `{primary}` property list: {e}")))?;
    Ok(Some(props))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{CommandId, ControlErrorCode};
    use rocx_layout::CaretPosition;
    use rocx_store::{
        OoxmlNode, OoxmlProperty, StoryScope, StyleDefinition, StyleKind, StyleOp,
        TransactionOptions, TreeDocOp, embedded_default_normal_dotx, new_document_from_template,
        ops::find_element_in_part, serialize_ooxml_part,
    };
    use serde_json::json;

    use crate::commands::CommandRequest;
    use crate::selection::DocumentSelection;
    use crate::session::{EditorSession, SessionConfig};
    use crate::slots::{execute_slot, slot_state};

    #[test]
    fn style_apply_sets_paragraph_and_character_styles_atomically_and_rejects_unknown_ids() {
        let tpl = embedded_default_normal_dotx();
        let pkg = new_document_from_template(&tpl, None, true).expect("doc from Normal.dotx");
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        let mut emphasis = StyleDefinition::new(StyleKind::Character, "Emphasis", "Emphasis");
        emphasis.based_on = Some("DefaultParagraphFont".to_owned());
        emphasis.r_pr = vec![OoxmlProperty::flag("i")];
        session
            .apply_style_op(
                StyleOp::CreateStyle(emphasis),
                TransactionOptions::interactive(),
            )
            .unwrap();

        let part_id = session.package().main_part_id().clone();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "First line" }),
            ))
            .unwrap();
        let split_out = session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.splitParagraph").unwrap(),
                json!({}),
            ))
            .unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let p1 = rocx_contracts::NodeId(split_out.data["paragraphId"].as_u64().unwrap());
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Second line" }),
            ))
            .unwrap();

        // Preserve direct paragraph alignment + mixed run bold across runs.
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
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 5,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("paragraph.align").unwrap(),
                json!({ "align": "center" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("text.bold").unwrap(),
                json!({ "value": true }),
            ))
            .unwrap();

        // Select across both paragraphs and apply Heading1 paragraph style atomically.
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
                        part_id: part_id.clone(),
                        paragraph_id: p1,
                        utf16_offset: 6,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        let before_slot = slot_state(&session, "styles.gallery");
        assert!(before_slot.enabled);
        assert!(!before_slot.active);

        let apply_p = session
            .execute_command(CommandRequest::new(
                CommandId::new("style.apply").unwrap(),
                json!({ "styleId": "Heading1" }),
            ))
            .unwrap();
        assert!(apply_p.changed);

        let after_slot = slot_state(&session, "styles.gallery");
        assert!(after_slot.enabled);
        assert!(after_slot.active);

        let xml_after_p =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert_eq!(
            xml_after_p
                .matches(r#"<w:pStyle w:val="Heading1"/>"#)
                .count(),
            2
        );
        assert!(xml_after_p.contains(r#"<w:jc w:val="center"/>"#));

        // Unknown styleId rejects cleanly without mutating store.
        let rev_before_err = session.snapshot().revision;
        let missing_err = session
            .execute_command(CommandRequest::new(
                CommandId::new("style.apply").unwrap(),
                json!({ "styleId": "NoSuchStyle" }),
            ))
            .expect_err("unknown styleId must reject");
        assert_ne!(
            missing_err.control_error_code(),
            ControlErrorCode::InternalError
        );
        assert_eq!(session.snapshot().revision, rev_before_err);

        // Table style cannot be applied as paragraph/character style via style.apply.
        let table_err = session
            .execute_command(CommandRequest::new(
                CommandId::new("style.apply").unwrap(),
                json!({ "styleId": "TableGrid" }),
            ))
            .expect_err("table style must reject");
        assert_eq!(table_err.control_error_code(), ControlErrorCode::BadRequest);
        assert_eq!(session.snapshot().revision, rev_before_err);

        // Single undo reverts multi-paragraph Heading1 application.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        let xml_after_undo =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(!xml_after_undo.contains(r#"<w:pStyle w:val="Heading1"/>"#));

        assert_character_styles_and_collapsed_caret(&mut session, part_id, p0, p1);
    }

    fn assert_character_styles_and_collapsed_caret(
        session: &mut EditorSession,
        part_id: rocx_contracts::PartId,
        p0: rocx_contracts::NodeId,
        p1: rocx_contracts::NodeId,
    ) {
        // Non-collapsed range over mixed bold/unbold runs applies <w:rStyle> per run without clobbering bold.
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
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 10,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("style.apply").unwrap(),
                json!({ "styleId": "Emphasis" }),
            ))
            .unwrap();
        assert!(session.pending_run_props().is_none());
        assert!(
            slot_state(session, "styles.gallery").active,
            "non-collapsed range with Emphasis character style must mark styles.gallery active"
        );
        let p0_elem = find_element_in_part(session.package().main_part(), p0).unwrap();
        let runs: Vec<_> = p0_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("r"))
            .collect();
        assert_eq!(runs.len(), 2);
        let run0_xml = format!("{:?}", runs[0]);
        let run1_xml = format!("{:?}", runs[1]);
        assert!(run0_xml.contains("Emphasis") && run0_xml.contains("\"b\""));
        assert!(run1_xml.contains("Emphasis") && !run1_xml.contains("\"b\""));

        // Collapsed caret inside a run carrying <w:rStyle w:val="Emphasis"/> in a Normal paragraph is active.
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 2,
                },
            ))
            .unwrap();
        assert!(
            slot_state(session, "styles.gallery").active,
            "collapsed caret inside Emphasis run must mark styles.gallery active"
        );

        // Missing styleId (json!({})) rejects cleanly without mutating.
        let rev_before_missing_param = session.snapshot().revision;
        let missing_param_err = session
            .execute_command(CommandRequest::new(
                CommandId::new("style.apply").unwrap(),
                json!({}),
            ))
            .expect_err("missing styleId must reject");
        assert_eq!(
            missing_param_err.control_error_code(),
            ControlErrorCode::BadRequest
        );
        assert_eq!(session.snapshot().revision, rev_before_missing_param);

        // Reselect [0, 10] and apply DefaultParagraphFont over selection.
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
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 10,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("style.apply").unwrap(),
                json!({ "styleId": "DefaultParagraphFont" }),
            ))
            .unwrap();
        assert!(!slot_state(session, "styles.gallery").active);
        let xml_dpf =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_dpf.contains(r#"<w:rStyle w:val="DefaultParagraphFont"/>"#));

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        let xml_undo_dpf =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(!xml_undo_dpf.contains("DefaultParagraphFont"));
        assert!(xml_undo_dpf.contains(r#"<w:rStyle w:val="Emphasis"/>"#));

        // Collapsed caret updates paragraph mark rPr and pending_run_props.
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: p1,
                    utf16_offset: 11,
                },
            ))
            .unwrap();
        execute_slot(session, "styles.gallery", Some(json!("Emphasis"))).unwrap();
        let p1_elem = find_element_in_part(session.package().main_part(), p1).unwrap();
        let p1_ppr_rpr = p1_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pPr"))
            .and_then(|ppr| {
                ppr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.is_wml("rPr"))
            })
            .expect("collapsed character style updates pPr/rPr");
        assert!(
            p1_ppr_rpr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("rStyle") && e.wml_attr("val") == Some("Emphasis"))
        );
        let _ = TreeDocOp::InsertText {
            paragraph_id: p0,
            offset: 0,
            text: String::new(),
        };
    }

    #[test]
    fn apply_theme_updates_theme1_xml_resolves_in_theme_catalog_and_undoes_cleanly() {
        use rocx_layout::{RgbColor, ThemeCatalog};
        use rocx_store::validate_package_invariants;

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

        session
            .execute_command(CommandRequest::new(
                CommandId::new("design.applyTheme").unwrap(),
                json!({ "theme": "Facet" }),
            ))
            .expect("apply Facet theme");
        validate_package_invariants(session.package()).expect("invariants valid after applyTheme");
        let theme_facet = ThemeCatalog::from_package(session.package());
        assert_eq!(
            theme_facet.resolve_color("accent1"),
            Some(RgbColor::new(0x90, 0xC2, 0x26))
        );
        assert_eq!(
            theme_facet.fonts().major_latin.as_deref(),
            Some("Trebuchet MS")
        );
        assert_eq!(
            theme_facet.fonts().minor_latin.as_deref(),
            Some("Trebuchet MS")
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("design.applyColorScheme").unwrap(),
                json!({ "scheme": "Ion" }),
            ))
            .expect("apply Ion color scheme");
        validate_package_invariants(session.package())
            .expect("invariants valid after applyColorScheme");
        let theme_ion_colors = ThemeCatalog::from_package(session.package());
        assert_eq!(
            theme_ion_colors.resolve_color("accent1"),
            Some(RgbColor::new(0xB0, 0x15, 0x13))
        );
        assert_eq!(
            theme_ion_colors.fonts().major_latin.as_deref(),
            Some("Trebuchet MS")
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("design.applyFontScheme").unwrap(),
                json!({ "scheme": "Organic" }),
            ))
            .expect("apply Organic font scheme");
        validate_package_invariants(session.package())
            .expect("invariants valid after applyFontScheme");
        let theme_organic_fonts = ThemeCatalog::from_package(session.package());
        assert_eq!(
            theme_organic_fonts.resolve_color("accent1"),
            Some(RgbColor::new(0xB0, 0x15, 0x13))
        );
        assert_eq!(
            theme_organic_fonts.fonts().major_latin.as_deref(),
            Some("Garamond")
        );
        assert_eq!(
            theme_organic_fonts.fonts().minor_latin.as_deref(),
            Some("Garamond")
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .expect("undo font scheme");
        let after_undo_1 = ThemeCatalog::from_package(session.package());
        assert_eq!(
            after_undo_1.fonts().major_latin.as_deref(),
            Some("Trebuchet MS")
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .expect("undo color scheme");
        let after_undo_2 = ThemeCatalog::from_package(session.package());
        assert_eq!(
            after_undo_2.resolve_color("accent1"),
            Some(RgbColor::new(0x90, 0xC2, 0x26))
        );

        // Verify all 6 curated presets round-trip through design.applyTheme and StyleCascade.
        for preset in super::THEME_PRESETS {
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("design.applyTheme").unwrap(),
                    json!({ "theme": preset.id }),
                ))
                .unwrap();
            let cat = ThemeCatalog::from_package(session.package());
            assert_eq!(
                cat.resolve_color("accent1"),
                RgbColor::from_hex(preset.accents[0])
            );
            assert_eq!(cat.fonts().major_latin.as_deref(), Some(preset.major_latin));
            assert_eq!(cat.fonts().minor_latin.as_deref(), Some(preset.minor_latin));
            let resolved_run = session.style_cascade().resolve_run_with_props(
                &rocx_layout::ResolvedRunStyle::default(),
                None,
                &[OoxmlProperty::with_attrs(
                    "color",
                    [("themeColor", "accent1")],
                )],
            );
            assert_eq!(resolved_run.color, RgbColor::from_hex(preset.accents[0]));
        }

        // Unknown preset rejects cleanly with BadRequest.
        let bad = session
            .execute_command(CommandRequest::new(
                CommandId::new("design.applyTheme").unwrap(),
                json!({ "theme": "DoesNotExist" }),
            ))
            .unwrap_err();
        assert!(matches!(bad, crate::error::CommandError::BadRequest(_)));

        // Custom color & font schemes work cleanly.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("design.applyColorScheme").unwrap(),
                json!({ "name": "Brand", "accent1": "112233" }),
            ))
            .unwrap();
        assert_eq!(
            ThemeCatalog::from_package(session.package()).resolve_color("accent1"),
            Some(RgbColor::new(0x11, 0x22, 0x33))
        );
        session
            .execute_command(CommandRequest::new(
                CommandId::new("design.applyFontScheme").unwrap(),
                json!({ "name": "BrandFonts", "majorLatin": "Georgia", "minorLatin": "Verdana" }),
            ))
            .unwrap();
        assert_eq!(
            ThemeCatalog::from_package(session.package())
                .fonts()
                .major_latin
                .as_deref(),
            Some("Georgia")
        );
    }

    #[test]
    fn apply_theme_preset_preserves_east_asian_and_cs_typefaces() {
        use rocx_layout::ThemeCatalog;

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("design.applyFontScheme").unwrap(),
                json!({
                    "name": "CjkRtlFonts",
                    "majorLatin": "Georgia",
                    "minorLatin": "Verdana",
                    "majorEastAsia": "Yu Gothic",
                    "minorEastAsia": "Meiryo",
                    "majorCs": "Segoe UI",
                    "minorCs": "Tahoma"
                }),
            ))
            .unwrap();

        // Preset themes and font schemes leave existing <a:ea> and <a:cs> typefaces intact.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("design.applyTheme").unwrap(),
                json!({ "theme": "Facet" }),
            ))
            .unwrap();
        let after_preset_theme = ThemeCatalog::from_package(session.package());
        assert_eq!(
            after_preset_theme.fonts().major_latin.as_deref(),
            Some("Trebuchet MS")
        );
        assert_eq!(
            after_preset_theme.fonts().major_east_asia.as_deref(),
            Some("Yu Gothic")
        );
        assert_eq!(
            after_preset_theme.fonts().minor_east_asia.as_deref(),
            Some("Meiryo")
        );
        assert_eq!(
            after_preset_theme.fonts().major_cs.as_deref(),
            Some("Segoe UI")
        );
        assert_eq!(
            after_preset_theme.fonts().minor_cs.as_deref(),
            Some("Tahoma")
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("design.applyFontScheme").unwrap(),
                json!({ "scheme": "Slate" }),
            ))
            .unwrap();
        let after_preset_fonts = ThemeCatalog::from_package(session.package());
        assert_eq!(
            after_preset_fonts.fonts().major_latin.as_deref(),
            Some("Segoe UI Light")
        );
        assert_eq!(
            after_preset_fonts.fonts().major_east_asia.as_deref(),
            Some("Yu Gothic")
        );
        assert_eq!(
            after_preset_fonts.fonts().minor_cs.as_deref(),
            Some("Tahoma")
        );
    }

    fn verify_section_presets_roundtrip(session: &mut EditorSession) {
        use rocx_store::{settings_part_id, validate_package_invariants};

        let list_res = session
            .execute_command(CommandRequest::new(
                CommandId::new("section.listPresets").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(!list_res.changed);
        let presets = list_res.data["presets"].as_array().expect("presets array");
        assert_eq!(presets.len(), super::SECTION_PAGE_PRESETS.len());
        let preset_ids: Vec<&str> = presets.iter().filter_map(|p| p["id"].as_str()).collect();
        for expected in [
            "StandardPortrait",
            "StandardLandscape",
            "BookFacingSpread",
            "TwoColumnAcademic",
            "CompactNarrow",
            "ExecutiveA4",
        ] {
            assert!(preset_ids.contains(&expected), "missing preset {expected}");
        }
        assert_eq!(
            list_res.data["currentSection"]["pageWidthTwips"].as_i64(),
            Some(12_240)
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Intro" }),
            ))
            .unwrap();
        let apply_book = session
            .execute_command(CommandRequest::new(
                CommandId::new("section.applyPreset").unwrap(),
                json!({ "presetId": "BookFacingSpread" }),
            ))
            .unwrap();
        assert!(apply_book.changed);
        validate_package_invariants(session.package()).unwrap();
        let main_xml =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(main_xml.contains("<w:titlePg"));
        assert!(main_xml.contains(r#"w:gutter="360""#));
        let settings_xml = String::from_utf8(
            serialize_ooxml_part(
                session
                    .package()
                    .part(&settings_part_id(session.package()).unwrap())
                    .unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(settings_xml.contains("mirrorMargins"));

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        let settings_after_undo = String::from_utf8(
            serialize_ooxml_part(
                session
                    .package()
                    .part(&settings_part_id(session.package()).unwrap())
                    .unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(!settings_after_undo.contains("mirrorMargins"));

        let apply_break = session
            .execute_command(CommandRequest::new(
                CommandId::new("section.applyPreset").unwrap(),
                json!({
                    "presetId": "StandardLandscape",
                    "insertBreak": true,
                    "breakType": "nextPage"
                }),
            ))
            .unwrap();
        assert!(apply_break.changed);
        validate_package_invariants(session.package()).unwrap();
        let body_xml =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert!(body_xml.contains(r#"w:orient="landscape""#));
        assert!(body_xml.matches("<w:sectPr").count() >= 2);
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.undo").unwrap(),
                json!({}),
            ))
            .unwrap();
        let body_after_break_undo =
            String::from_utf8(serialize_ooxml_part(session.package().main_part()).unwrap())
                .unwrap();
        assert_eq!(body_after_break_undo.matches("<w:sectPr").count(), 1);
        assert!(!body_after_break_undo.contains(r#"w:orient="landscape""#));
    }

    fn verify_table_style_create_and_dup(session: &mut EditorSession) {
        use rocx_store::{TableStyleRegion, get_style};

        session
            .execute_command(CommandRequest::new(
                CommandId::new("style.createTableStyle").unwrap(),
                json!({
                    "styleId": "RocxModernGrid",
                    "name": "Rocx Modern Grid",
                    "rowBandSize": 2,
                    "colBandSize": 1,
                    "cellFillHex": "FAFAFA",
                    "tblBorders": [
                        { "edge": "Top", "val": "single", "sizeEighthsPt": 8, "spacePt": 0, "color": "224466" },
                        { "edge": "Bottom", "val": "single", "sizeEighthsPt": 8, "spacePt": 0, "color": "224466" }
                    ],
                    "conditionals": [
                        {
                            "region": "firstRow",
                            "cellFillHex": "1F4E79",
                            "cellVerticalAlign": "center",
                            "rPr": [
                                { "local_name": "b", "attributes": {} },
                                { "local_name": "color", "attributes": { "val": "FFFFFF" } }
                            ]
                        },
                        { "region": "band1Horz", "cellFillHex": "EBF1F5" },
                        {
                            "region": "lastRow",
                            "cellFillHex": "D9E1F2",
                            "rPr": [{ "local_name": "b", "attributes": {} }]
                        }
                    ]
                }),
            ))
            .unwrap();

        session
            .execute_command(CommandRequest::new(
                CommandId::new("style.duplicateTableStyle").unwrap(),
                json!({
                    "sourceStyleId": "RocxModernGrid",
                    "newStyleId": "RocxModernGridAlt",
                    "newName": "Rocx Modern Grid Alt"
                }),
            ))
            .unwrap();
        let src_def = get_style(session.package(), "RocxModernGrid").expect("source style");
        let dup_def = get_style(session.package(), "RocxModernGridAlt").expect("dup style");
        assert_eq!(dup_def.kind, StyleKind::Table);
        assert_eq!(dup_def.name, "Rocx Modern Grid Alt");
        assert_eq!(dup_def.tbl_style_pr, src_def.tbl_style_pr);
        assert_eq!(dup_def.tbl_borders, src_def.tbl_borders);
        assert_eq!(dup_def.tbl_style_pr.len(), 3);
        assert!(
            dup_def
                .tbl_style_pr
                .iter()
                .any(|c| c.region == TableStyleRegion::FirstRow)
        );
        assert!(
            dup_def
                .tbl_style_pr
                .iter()
                .any(|c| c.region == TableStyleRegion::Band1Horz)
        );
    }

    fn verify_style_update_and_select_all(
        session: &mut EditorSession,
        part_id: &rocx_contracts::PartId,
        pids: &[rocx_contracts::NodeId],
    ) {
        use rocx_store::get_style;

        for &target_pid in &[pids[0], pids[2]] {
            session
                .set_selection(DocumentSelection::collapsed(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: target_pid,
                        utf16_offset: 0,
                    },
                ))
                .unwrap();
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("style.apply").unwrap(),
                    json!({ "styleId": "Heading1" }),
                ))
                .unwrap();
        }
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: pids[0],
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: pids[0],
                        utf16_offset: 5,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        for (cmd_id, params) in [
            ("text.bold", json!({ "value": true })),
            ("text.color", json!({ "color": "C00000" })),
            ("paragraph.align", json!({ "align": "center" })),
            ("style.updateFromSelection", json!({})),
        ] {
            session
                .execute_command(CommandRequest::new(CommandId::new(cmd_id).unwrap(), params))
                .unwrap();
        }
        let h1 = get_style(session.package(), "Heading1").expect("Heading1 updated");
        assert!(h1.r_pr.iter().any(|p| {
            p.local_name == "color" && p.attributes.get("val").map(String::as_str) == Some("C00000")
        }));
        assert!(h1.p_pr.iter().any(|p| {
            p.local_name == "jc" && p.attributes.get("val").map(String::as_str) == Some("center")
        }));

        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: pids[1],
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        let sel_res = session
            .execute_command(CommandRequest::new(
                CommandId::new("style.selectAllInstances").unwrap(),
                json!({ "styleId": "Heading1" }),
            ))
            .unwrap();
        assert_eq!(sel_res.data["count"].as_u64(), Some(2));
        let found_ids: Vec<u64> = sel_res.data["paragraphIds"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_u64())
            .collect();
        assert_eq!(found_ids, vec![pids[0].0, pids[2].0]);
        assert_eq!(session.ordered_selection().start.paragraph_id, pids[0]);

        let normal_sel = session
            .execute_command(CommandRequest::new(
                CommandId::new("style.selectAllInstances").unwrap(),
                json!({ "styleId": "Normal" }),
            ))
            .unwrap();
        assert_eq!(normal_sel.data["count"].as_u64(), Some(1));
        assert_eq!(
            normal_sel.data["paragraphIds"].as_array().unwrap()[0].as_u64(),
            Some(pids[1].0)
        );
    }

    fn verify_sticky_painter_and_errors(
        session: &mut EditorSession,
        part_id: &rocx_contracts::PartId,
        pids: &[rocx_contracts::NodeId],
    ) {
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: pids[0],
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: pids[0],
                        utf16_offset: 3,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.formatPainterToggle").unwrap(),
                json!({ "sticky": true }),
            ))
            .unwrap();
        assert!(session.format_painter().active && session.format_painter().sticky);

        for &target in &[pids[1], pids[2]] {
            session
                .set_selection(
                    DocumentSelection::new(
                        StoryScope::Body,
                        CaretPosition {
                            part_id: part_id.clone(),
                            paragraph_id: target,
                            utf16_offset: 0,
                        },
                        CaretPosition {
                            part_id: part_id.clone(),
                            paragraph_id: target,
                            utf16_offset: 5,
                        },
                    )
                    .unwrap(),
                )
                .unwrap();
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("edit.formatPainterApply").unwrap(),
                    json!({}),
                ))
                .unwrap();
            assert!(session.format_painter().active && session.format_painter().sticky);
        }

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.formatPainterToggle").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(!session.format_painter().active && !session.format_painter().sticky);

        let all_h1_after_paint = session
            .execute_command(CommandRequest::new(
                CommandId::new("style.selectAllInstances").unwrap(),
                json!({ "styleId": "Heading1" }),
            ))
            .unwrap();
        assert_eq!(all_h1_after_paint.data["count"].as_u64(), Some(3));

        for (cmd_id, params) in [
            ("section.applyPreset", json!({ "presetId": "DoesNotExist" })),
            (
                "section.applyPreset",
                json!({ "presetId": "CompactNarrow", "insertBreak": true, "breakType": "diagonal" }),
            ),
            (
                "style.duplicateTableStyle",
                json!({ "sourceStyleId": "Heading1", "newStyleId": "BadDup", "newName": "Bad" }),
            ),
            (
                "style.selectAllInstances",
                json!({ "styleId": "MissingStyleId" }),
            ),
        ] {
            assert!(
                session
                    .execute_command(CommandRequest::new(CommandId::new(cmd_id).unwrap(), params))
                    .is_err()
            );
        }
    }

    #[test]
    fn section_presets_table_style_create_duplicate_update_from_selection_and_sticky_painter() {
        let pkg = rocx_store::new_document_from_template(
            &rocx_store::embedded_default_normal_dotx(),
            None,
            true,
        )
        .unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let part_id = session.package().main_part_id().clone();

        verify_section_presets_roundtrip(&mut session);
        verify_table_style_create_and_dup(&mut session);

        for text in ["SecondHeading", "ThirdHeading"] {
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("edit.splitParagraph").unwrap(),
                    json!({}),
                ))
                .unwrap();
            session
                .execute_command(CommandRequest::new(
                    CommandId::new("edit.insertText").unwrap(),
                    json!({ "text": text }),
                ))
                .unwrap();
        }
        let pids = session.store().body().index().paragraphs().to_vec();
        assert_eq!(pids.len(), 3);

        verify_style_update_and_select_all(&mut session, &part_id, &pids);
        verify_sticky_painter_and_errors(&mut session, &part_id, &pids);
    }

    #[test]
    fn style_create_modify_round_trip_tabs_borders_frame_numbering_language_and_shortcut() {
        let pkg = rocx_store::new_document_from_template(
            &rocx_store::embedded_default_normal_dotx(),
            None,
            true,
        )
        .unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        session
            .execute_command(CommandRequest::new(
                CommandId::new("style.create").unwrap(),
                json!({
                    "styleId": "CalloutStyle",
                    "name": "Callout Style",
                    "kind": "paragraph",
                    "basedOn": "Normal",
                    "pPr": [
                        { "local_name": "framePr", "attributes": { "w": "2880", "hRule": "auto", "wrap": "around", "hAnchor": "margin", "vAnchor": "text", "xAlign": "right", "hSpace": "180" } },
                        { "local_name": "shd", "attributes": { "val": "clear", "fill": "F2F4F8" } }
                    ],
                    "rPr": [
                        { "local_name": "lang", "attributes": { "val": "pt-BR" } },
                        { "local_name": "noProof", "attributes": {} }
                    ],
                    "pBorders": [
                        { "edge": "left", "val": "single", "sizeEighthsPt": 24, "spacePt": 6, "color": "2563EB" },
                        { "edge": "bottom", "val": "dashed", "sizeEighthsPt": 8, "spacePt": 4, "color": "64748B" }
                    ],
                    "pTabs": [
                        { "positionTwips": 1440, "alignment": "right", "leader": "dot" }
                    ],
                    "numberingPreset": { "preset": "decimalOutline", "ilvl": 1 },
                    "shortcut": {
                        "modifiers": { "primary": true, "ctrl": false, "shift": true, "alt": false, "meta": false },
                        "key": { "Char": "k" }
                    }
                }),
            ))
            .expect("create style with all format categories");

        let got = session
            .execute_command(CommandRequest::new(
                CommandId::new("style.get").unwrap(),
                json!({ "styleId": "CalloutStyle" }),
            ))
            .unwrap();
        assert_eq!(got.data["style"]["p_borders"].as_array().unwrap().len(), 2);
        assert_eq!(got.data["style"]["p_tabs"].as_array().unwrap().len(), 1);
        assert!(got.data["style"]["p_num_pr"].is_object());
        assert_eq!(got.data["style"]["p_num_pr"]["ilvl"], 1);
        assert!(got.data["shortcut"].is_object());

        let shortcuts = session
            .execute_command(CommandRequest::new(
                CommandId::new("style.listShortcuts").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert_eq!(shortcuts.data["shortcuts"].as_array().unwrap().len(), 1);

        // Single undo reverts style + numbering definition + shortcut atomically.
        assert!(session.undo().is_some());
        assert!(rocx_store::get_style(session.package(), "CalloutStyle").is_none());
        assert!(session.style_shortcuts().is_empty());

        // Redo restores all of them.
        assert!(session.redo().is_some());
        assert!(rocx_store::get_style(session.package(), "CalloutStyle").is_some());
        assert_eq!(session.style_shortcuts().len(), 1);

        // Modify clears numbering and shortcut, while preserving borders when pBorders is omitted.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("style.modify").unwrap(),
                json!({
                    "styleId": "CalloutStyle",
                    "pNumPr": null,
                    "shortcut": null
                }),
            ))
            .unwrap();
        let after_mod = session
            .execute_command(CommandRequest::new(
                CommandId::new("style.get").unwrap(),
                json!({ "styleId": "CalloutStyle" }),
            ))
            .unwrap();
        assert_eq!(
            after_mod.data["style"]["p_borders"]
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(after_mod.data["style"]["p_num_pr"].is_null());
        assert!(after_mod.data["shortcut"].is_null());
    }
}
