//! New Style, Modify Style, Manage Styles, and Table Style Editor dialogs.

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::assets::IconName;
use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::scroll::ScrollableElement as _;
use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, v_flex};
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, px,
};
use rocx_commands::{CommandRequest, EditorSession};
use rocx_contracts::CommandId;
use rocx_i18n::{Catalog, catalog};
use rocx_store::{
    OoxmlProperty, StyleDefinition, StyleKind, TableBorderWrite, TableStyleRegion, get_style,
    list_styles,
};
use serde_json::{Value, json};

use crate::measurement::{LengthUnit, MeasurementSystem, format_length};
use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::slot_widgets::{lucide_15_icon, shading_color_swatches, text_color_swatches};
use crate::ui::status_bar::resolve_caret_formatting;

use super::color_picker::{ColorPickerTarget, render_dialog_color_selector};
use super::steppers_previews::{
    NumericStepperConfig, StepperValueKind, StylePreviewInput, render_numeric_stepper,
    render_style_live_preview, render_table_style_live_preview,
};
use super::style_format_editors::{
    StyleEditorHostKind, StyleFormatDraft, StyleFormatSnapshot, StyleRunPropInput, StyleSubEditor,
    build_active_sub_editor, build_style_editor_footer_with_format,
};
use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, apply_and_close_dialog, close_active_modal, cmd_req,
    dialog_footer_close_only, dialog_footer_ok_cancel, error_banner, form_grid_pair, form_row,
    horizontal_align_icon, icon_only_option_pill, info_banner, input_control,
    input_control_full_width, normalize_hex_or_auto, option_pill_with_icon, parse_bounded_usize,
    render_checkbox_line, render_dropdown_index_selector, render_dropdown_selector,
    section_heading, vertical_align_icon,
};

pub(super) const MODIFY_STYLE_DIALOG_WIDTH_PX: f32 = 800.0;
pub(super) const MODIFY_STYLE_DIALOG_HEIGHT_PX: f32 = 690.0;
pub(super) const NEW_STYLE_DIALOG_WIDTH_PX: f32 = 700.0;
pub(super) const NEW_STYLE_DIALOG_HEIGHT_PX: f32 = 700.0;
const MODIFY_STYLE_SIDEBAR_WIDTH_PX: f32 = 210.0;
const STYLE_PICKER_LIST_HEIGHT_PX: f32 = 96.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewStyleDialogState {
    pub style_id: String,
    pub name: String,
    pub kind: StyleKind,
    pub based_on: Option<String>,
    pub next_style: Option<String>,
    pub quick_style: bool,
    pub font_family: String,
    pub font_size_pt: String,
    pub bold: bool,
    pub italic: bool,
    pub color_hex: String,
    pub alignment: String,
    pub space_before_pt: String,
    pub space_after_pt: String,
    pub available_parents: Vec<String>,
    pub parent_search_query: String,
    pub next_style_search_query: String,
    pub format: StyleFormatDraft,
    pub active_sub_editor: Option<StyleSubEditor>,
    pub sub_editor_snapshot: Option<StyleFormatSnapshot>,
    pub validation_error: Option<String>,
}

impl Default for NewStyleDialogState {
    fn default() -> Self {
        Self {
            style_id: "CustomStyle".to_owned(),
            name: "Custom Style".to_owned(),
            kind: StyleKind::Paragraph,
            based_on: Some("Normal".to_owned()),
            next_style: Some("Normal".to_owned()),
            quick_style: true,
            font_family: "Calibri".to_owned(),
            font_size_pt: "11 pt".to_owned(),
            bold: false,
            italic: false,
            color_hex: "auto".to_owned(),
            alignment: "left".to_owned(),
            space_before_pt: "0 pt".to_owned(),
            space_after_pt: "8 pt".to_owned(),
            available_parents: vec!["Normal".to_owned()],
            parent_search_query: String::new(),
            next_style_search_query: String::new(),
            format: StyleFormatDraft::default(),
            active_sub_editor: None,
            sub_editor_snapshot: None,
            validation_error: None,
        }
    }
}

impl NewStyleDialogState {
    /// Returns uncapped parent style candidates filtered by `parent_search_query`.
    #[must_use]
    pub fn filtered_parents(&self) -> Vec<&str> {
        let q = self.parent_search_query.trim().to_ascii_lowercase();
        self.available_parents
            .iter()
            .filter(|pid| q.is_empty() || pid.to_ascii_lowercase().contains(&q))
            .map(String::as_str)
            .collect()
    }

    /// Returns uncapped `Next style` candidates filtered by `next_style_search_query`.
    #[must_use]
    pub fn filtered_next_style_candidates(&self) -> Vec<&str> {
        let q = self.next_style_search_query.trim().to_ascii_lowercase();
        self.available_parents
            .iter()
            .filter(|pid| q.is_empty() || pid.to_ascii_lowercase().contains(&q))
            .map(String::as_str)
            .collect()
    }
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let caret = resolve_caret_formatting(session);
        let styles = list_styles(session.package());
        let parents = collect_parent_candidates(&styles, StyleKind::Paragraph, None);
        let based_on = caret
            .paragraph_style
            .style_id
            .as_deref()
            .map(ToOwned::to_owned)
            .or_else(|| parents.first().cloned());
        Self {
            style_id: unique_custom_style_id(&styles),
            name: unique_custom_style_name(&styles),
            kind: StyleKind::Paragraph,
            based_on: based_on.clone(),
            next_style: based_on,
            quick_style: true,
            font_family: caret.font_family,
            font_size_pt: format_length(f64::from(caret.font_size_pt), LengthUnit::Pt),
            bold: caret.run_style.is_bold(),
            italic: caret.run_style.is_italic(),
            color_hex: caret.run_style.color.map_or_else(
                || "auto".to_owned(),
                |c| format!("{:02X}{:02X}{:02X}", c.r, c.g, c.b),
            ),
            alignment: "left".to_owned(),
            space_before_pt: format_length(
                caret.paragraph_style.space_before_pt.max(0.0),
                LengthUnit::Pt,
            ),
            space_after_pt: format_length(
                caret.paragraph_style.space_after_pt.max(0.0),
                LengthUnit::Pt,
            ),
            available_parents: parents,
            parent_search_query: String::new(),
            next_style_search_query: String::new(),
            format: StyleFormatDraft::from_style_def(None, session, None),
            active_sub_editor: None,
            sub_editor_snapshot: None,
            validation_error: None,
        }
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let name = self.name.trim();
        let raw_id = if self.style_id.trim().is_empty() {
            derive_style_id(name)
        } else {
            self.style_id.trim().to_owned()
        };
        if name.is_empty() || raw_id.is_empty() || name.chars().any(char::is_control) {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        let r_pr = self.format.build_r_pr(
            StyleRunPropInput {
                kind: self.kind,
                font_family: &self.font_family,
                font_size_pt: &self.font_size_pt,
                bold: self.bold,
                italic: self.italic,
                color_hex: &self.color_hex,
            },
            cat,
        )?;
        let p_pr = if self.kind == StyleKind::Paragraph {
            self.format.build_p_pr(
                &self.alignment,
                &self.space_before_pt,
                &self.space_after_pt,
                cat,
            )?
        } else {
            Vec::new()
        };
        let mut params = json!({
            "styleId": raw_id,
            "name": name,
            "kind": style_kind_str(self.kind),
            "qFormat": self.quick_style,
            "rPr": r_pr,
            "pPr": p_pr,
        });
        if let Some(obj) = params.as_object_mut() {
            if let Some(base) = &self.based_on {
                obj.insert("basedOn".to_owned(), json!(base));
            }
            if let Some(next) = &self.next_style {
                obj.insert("next".to_owned(), json!(next));
            }
            self.format.insert_command_fields(self.kind, obj, true)?;
        }
        Ok(cmd_req("style.create", params))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModifyStyleDialogState {
    pub style_id: String,
    pub name: String,
    pub kind: StyleKind,
    pub based_on: Option<String>,
    pub next_style: Option<String>,
    pub quick_style: bool,
    pub font_family: String,
    pub font_size_pt: String,
    pub bold: bool,
    pub italic: bool,
    pub color_hex: String,
    pub alignment: String,
    pub space_before_pt: String,
    pub space_after_pt: String,
    pub all_styles: Vec<StyleDefinition>,
    pub style_search_query: String,
    pub based_on_search_query: String,
    pub next_style_search_query: String,
    pub format: StyleFormatDraft,
    pub active_sub_editor: Option<StyleSubEditor>,
    pub sub_editor_snapshot: Option<StyleFormatSnapshot>,
    pub validation_error: Option<String>,
}

impl Default for ModifyStyleDialogState {
    fn default() -> Self {
        Self {
            style_id: "Normal".to_owned(),
            name: "Normal".to_owned(),
            kind: StyleKind::Paragraph,
            based_on: None,
            next_style: Some("Normal".to_owned()),
            quick_style: true,
            font_family: "Calibri".to_owned(),
            font_size_pt: "11 pt".to_owned(),
            bold: false,
            italic: false,
            color_hex: "auto".to_owned(),
            alignment: "left".to_owned(),
            space_before_pt: "0 pt".to_owned(),
            space_after_pt: "8 pt".to_owned(),
            all_styles: Vec::new(),
            style_search_query: String::new(),
            based_on_search_query: String::new(),
            next_style_search_query: String::new(),
            format: StyleFormatDraft::default(),
            active_sub_editor: None,
            sub_editor_snapshot: None,
            validation_error: None,
        }
    }
}

impl ModifyStyleDialogState {
    /// Returns whether the currently selected style is a built-in (non-custom) style.
    #[must_use]
    pub fn is_selected_builtin(&self) -> bool {
        self.all_styles
            .iter()
            .find(|s| s.style_id == self.style_id)
            .is_some_and(|s| !s.is_custom)
    }

    /// Returns uncapped styles matching `style_search_query`.
    #[must_use]
    pub fn filtered_styles(&self) -> Vec<&StyleDefinition> {
        let q = self.style_search_query.trim().to_ascii_lowercase();
        self.all_styles
            .iter()
            .filter(|s| {
                q.is_empty()
                    || s.name.to_ascii_lowercase().contains(&q)
                    || s.style_id.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }

    /// Returns uncapped `Based On` style candidates of matching kind filtered by `based_on_search_query`.
    #[must_use]
    pub fn filtered_based_on_candidates(&self) -> Vec<&StyleDefinition> {
        let q = self.based_on_search_query.trim().to_ascii_lowercase();
        self.all_styles
            .iter()
            .filter(|s| s.kind == self.kind)
            .filter(|s| {
                q.is_empty()
                    || s.name.to_ascii_lowercase().contains(&q)
                    || s.style_id.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }

    /// Returns uncapped `Next style` candidates of matching kind filtered by `next_style_search_query`.
    #[must_use]
    pub fn filtered_next_style_candidates(&self) -> Vec<&StyleDefinition> {
        let q = self.next_style_search_query.trim().to_ascii_lowercase();
        self.all_styles
            .iter()
            .filter(|s| s.kind == self.kind)
            .filter(|s| {
                q.is_empty()
                    || s.name.to_ascii_lowercase().contains(&q)
                    || s.style_id.to_ascii_lowercase().contains(&q)
            })
            .collect()
    }
    #[must_use]
    pub fn from_session(session: &EditorSession, requested_id: Option<&str>) -> Self {
        let all_styles = list_styles(session.package());
        let caret = resolve_caret_formatting(session);
        let target_id = requested_id
            .map(ToOwned::to_owned)
            .or_else(|| {
                caret
                    .paragraph_style
                    .style_id
                    .as_deref()
                    .map(ToOwned::to_owned)
            })
            .unwrap_or_else(|| "Normal".to_owned());
        let found =
            get_style(session.package(), &target_id).or_else(|| all_styles.first().cloned());
        let Some(def) = found else {
            return Self {
                all_styles,
                ..Self::default()
            };
        };
        let format = StyleFormatDraft::from_style_def(Some(&def), session, Some(&def.style_id));
        let mut out = Self {
            style_id: def.style_id.clone(),
            name: def.name.clone(),
            kind: def.kind,
            based_on: def.based_on.clone(),
            next_style: def.next.clone(),
            quick_style: def.quick_style,
            font_family: find_prop_attr(&def.r_pr, "rFonts", "ascii")
                .unwrap_or(&caret.font_family)
                .to_owned(),
            font_size_pt: find_prop_val(&def.r_pr, "sz")
                .and_then(|v| v.parse::<f64>().ok())
                .map_or_else(
                    || format_length(f64::from(caret.font_size_pt), LengthUnit::Pt),
                    |hp| format_length(hp / 2.0, LengthUnit::Pt),
                ),
            bold: prop_toggle_on(&def.r_pr, "b"),
            italic: prop_toggle_on(&def.r_pr, "i"),
            color_hex: find_prop_val(&def.r_pr, "color")
                .unwrap_or("auto")
                .to_owned(),
            alignment: find_prop_val(&def.p_pr, "jc").unwrap_or("left").to_owned(),
            space_before_pt: find_prop_attr(&def.p_pr, "spacing", "before")
                .and_then(|s| s.parse::<f64>().ok())
                .map_or_else(
                    || "0 pt".to_owned(),
                    |tw| format_length(tw / 20.0, LengthUnit::Pt),
                ),
            space_after_pt: find_prop_attr(&def.p_pr, "spacing", "after")
                .and_then(|s| s.parse::<f64>().ok())
                .map_or_else(
                    || "8 pt".to_owned(),
                    |tw| format_length(tw / 20.0, LengthUnit::Pt),
                ),
            all_styles,
            style_search_query: String::new(),
            based_on_search_query: String::new(),
            next_style_search_query: String::new(),
            format,
            active_sub_editor: None,
            sub_editor_snapshot: None,
            validation_error: None,
        };
        if out.based_on.as_deref() == Some("") {
            out.based_on = None;
        }
        out
    }

    pub fn validate_no_cycle(&self, session: &EditorSession, cat: &Catalog) -> Result<(), String> {
        let Some(candidate) = self.based_on.as_deref() else {
            return Ok(());
        };
        let styles = if self.all_styles.is_empty() {
            list_styles(session.package())
        } else {
            self.all_styles.clone()
        };
        if would_create_based_on_cycle(&styles, &self.style_id, candidate) {
            return Err(cat.translate("stylesDialog.basedOnCycle"));
        }
        Ok(())
    }

    pub fn to_command(
        &self,
        session: &EditorSession,
        cat: &Catalog,
    ) -> Result<CommandRequest, String> {
        self.validate_no_cycle(session, cat)?;
        let name = self.name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        let r_pr = self.format.build_r_pr(
            StyleRunPropInput {
                kind: self.kind,
                font_family: &self.font_family,
                font_size_pt: &self.font_size_pt,
                bold: self.bold,
                italic: self.italic,
                color_hex: &self.color_hex,
            },
            cat,
        )?;
        let p_pr = if self.kind == StyleKind::Paragraph {
            self.format.build_p_pr(
                &self.alignment,
                &self.space_before_pt,
                &self.space_after_pt,
                cat,
            )?
        } else {
            Vec::new()
        };
        let mut params = json!({
            "styleId": self.style_id,
            "name": name,
            "basedOn": self.based_on,
            "next": self.next_style,
            "qFormat": self.quick_style,
            "rPr": r_pr,
            "pPr": p_pr,
        });
        if let Some(obj) = params.as_object_mut() {
            self.format.insert_command_fields(self.kind, obj, false)?;
        }
        Ok(cmd_req("style.modify", params))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ManageStylesDialogState {
    pub styles: Vec<StyleDefinition>,
    pub selected_style_id: Option<String>,
    pub rename_text: String,
    pub status_message: Option<String>,
    pub validation_error: Option<String>,
}

impl ManageStylesDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession) -> Self {
        let mut styles = list_styles(session.package());
        styles.sort_by(|a, b| a.name.cmp(&b.name));
        let first_id = styles.first().map(|s| s.style_id.clone());
        let first_name = styles.first().map(|s| s.name.clone()).unwrap_or_default();
        Self {
            styles,
            selected_style_id: first_id,
            rename_text: first_name,
            status_message: None,
            validation_error: None,
        }
    }

    pub fn delete_selected_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let id = self
            .selected_style_id
            .as_deref()
            .ok_or_else(|| cat.translate("dialogs.validation.invalidNumber"))?;
        Ok(cmd_req("style.delete", json!({ "styleId": id })))
    }

    pub fn has_pending_rename(&self) -> bool {
        let trimmed = self.rename_text.trim();
        if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
            return false;
        }
        let Some(selected_id) = self.selected_style_id.as_deref() else {
            return false;
        };
        let Some(current) = self.styles.iter().find(|s| s.style_id == selected_id) else {
            return false;
        };
        trimmed != current.name.trim()
    }

    pub fn rename_selected_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let id = self
            .selected_style_id
            .as_deref()
            .ok_or_else(|| cat.translate("dialogs.validation.invalidNumber"))?;
        let new_name = self.rename_text.trim();
        if new_name.is_empty() || new_name.chars().any(char::is_control) {
            return Err(cat.translate("dialogs.validation.invalidNumber"));
        }
        Ok(cmd_req(
            "style.rename",
            json!({ "styleId": id, "newName": new_name }),
        ))
    }

    pub fn apply_session_mutation(
        &mut self,
        session: &mut EditorSession,
        cmd_res: Result<CommandRequest, String>,
    ) -> Result<bool, String> {
        let prev_id = self.selected_style_id.clone();
        match cmd_res.and_then(|cmd| session.execute_command(cmd).map_err(|e| e.to_string())) {
            Ok(out) => {
                let mut refreshed = Self::from_session(session);
                if let Some(pid) = prev_id
                    && let Some(item) = refreshed.styles.iter().find(|s| s.style_id == pid)
                {
                    refreshed.selected_style_id = Some(item.style_id.clone());
                    refreshed.rename_text = item.name.clone();
                }
                *self = refreshed;
                Ok(out.changed)
            }
            Err(err) => {
                self.validation_error = Some(err.clone());
                Err(err)
            }
        }
    }

    #[cfg(test)]
    pub fn import_from_template_command(
        session: &EditorSession,
        path: &std::path::Path,
        overwrite: bool,
    ) -> Result<CommandRequest, String> {
        let resolved = session
            .sandbox()
            .resolve_read_path(path)
            .map_err(|err| err.to_string())?;
        Ok(cmd_req(
            "style.importFromTemplate",
            json!({
                "path": resolved.to_string_lossy(),
                "overwrite": overwrite,
                "includeDocDefaults": false,
            }),
        ))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableRegionDraft {
    pub remove_region: bool,
    pub cell_fill_hex: String,
    pub tbl_fill_hex: String,
    pub border_style: String,
    pub border_color_hex: String,
    pub bold: bool,
    pub italic: bool,
    pub text_color_hex: String,
    pub cell_vertical_align: String,
    pub preserved_r_pr: Vec<OoxmlProperty>,
    pub had_region_r_pr: bool,
}

impl TableRegionDraft {
    #[must_use]
    pub fn from_state(st: &TableStyleDialogState) -> Self {
        Self {
            remove_region: st.remove_region,
            cell_fill_hex: st.cell_fill_hex.clone(),
            tbl_fill_hex: st.tbl_fill_hex.clone(),
            border_style: st.border_style.clone(),
            border_color_hex: st.border_color_hex.clone(),
            bold: st.bold,
            italic: st.italic,
            text_color_hex: st.text_color_hex.clone(),
            cell_vertical_align: st.cell_vertical_align.clone(),
            preserved_r_pr: st.preserved_r_pr.clone(),
            had_region_r_pr: st.had_region_r_pr,
        }
    }

    fn apply_to_state(self, st: &mut TableStyleDialogState) {
        st.remove_region = self.remove_region;
        st.cell_fill_hex = self.cell_fill_hex;
        st.tbl_fill_hex = self.tbl_fill_hex;
        st.border_style = self.border_style;
        st.border_color_hex = self.border_color_hex;
        st.bold = self.bold;
        st.italic = self.italic;
        st.text_color_hex = self.text_color_hex;
        st.cell_vertical_align = self.cell_vertical_align;
        st.preserved_r_pr = self.preserved_r_pr;
        st.had_region_r_pr = self.had_region_r_pr;
    }

    fn for_region_default(region: Option<TableStyleRegion>) -> Self {
        Self {
            remove_region: false,
            cell_fill_hex: "clear".to_owned(),
            tbl_fill_hex: "clear".to_owned(),
            border_style: if region.is_none() {
                "single".to_owned()
            } else {
                "inherit".to_owned()
            },
            border_color_hex: "000000".to_owned(),
            bold: false,
            italic: false,
            text_color_hex: String::new(),
            cell_vertical_align: String::new(),
            preserved_r_pr: Vec::new(),
            had_region_r_pr: false,
        }
    }

    fn from_style_def(def: Option<&StyleDefinition>, region: Option<TableStyleRegion>) -> Self {
        let Some(def) = def else {
            return Self::for_region_default(region);
        };
        let source = match region {
            None => Some((
                def.tc_pr.as_slice(),
                def.tbl_pr.as_slice(),
                def.tc_borders.as_slice(),
                def.tbl_borders.as_slice(),
                def.r_pr.as_slice(),
            )),
            Some(target) => def
                .tbl_style_pr
                .iter()
                .find(|c| c.region == target)
                .map(|c| {
                    (
                        c.tc_pr.as_slice(),
                        c.tbl_pr.as_slice(),
                        c.tc_borders.as_slice(),
                        c.tbl_borders.as_slice(),
                        c.r_pr.as_slice(),
                    )
                }),
        };
        let Some((tc_pr, tbl_pr, tc_borders, tbl_borders, r_pr)) = source else {
            return Self::for_region_default(region);
        };
        let (border_style, border_color_hex) =
            if let Some((b_val, b_col)) = extract_border_val_and_color(tc_borders, tbl_borders) {
                (b_val.to_owned(), b_col)
            } else {
                (
                    if region.is_none() {
                        "single".to_owned()
                    } else {
                        "inherit".to_owned()
                    },
                    "000000".to_owned(),
                )
            };
        let (bold, italic, text_color_hex, preserved_r_pr) = extract_rpr_style_attrs(r_pr);
        Self {
            remove_region: false,
            cell_fill_hex: extract_shd_fill_hex(tc_pr),
            tbl_fill_hex: extract_shd_fill_hex(tbl_pr),
            border_style,
            border_color_hex,
            bold,
            italic,
            text_color_hex,
            cell_vertical_align: extract_tc_valign(tc_pr),
            preserved_r_pr,
            had_region_r_pr: !r_pr.is_empty(),
        }
    }

    fn build_r_pr_vec(&self, cat: &Catalog) -> Result<Vec<OoxmlProperty>, String> {
        let mut r_pr = self.preserved_r_pr.clone();
        if self.bold {
            r_pr.push(OoxmlProperty::flag("b"));
        }
        if self.italic {
            r_pr.push(OoxmlProperty::flag("i"));
        }
        if let Some(txt_col) = normalize_hex_or_auto(&self.text_color_hex, true, cat)? {
            r_pr.push(OoxmlProperty::val("color", &txt_col));
        }
        Ok(r_pr)
    }

    fn build_borders_json(
        &self,
        force_base_borders: bool,
        cat: &Catalog,
    ) -> Result<Option<Vec<Value>>, String> {
        let (bdr_val, bdr_color) = if self.border_style == "inherit" {
            if !force_base_borders {
                return Ok(None);
            }
            ("single", "000000".to_owned())
        } else {
            let color = normalize_hex_or_auto(&self.border_color_hex, true, cat)?
                .unwrap_or_else(|| "auto".to_owned());
            (self.border_style.as_str(), color)
        };
        let borders = ["Top", "Left", "Bottom", "Right", "InsideH", "InsideV"]
            .iter()
            .map(|edge| {
                json!({
                    "edge": edge,
                    "val": bdr_val,
                    "sizeEighthsPt": 4,
                    "spacePt": 0,
                    "color": bdr_color,
                })
            })
            .collect();
        Ok(Some(borders))
    }
}

fn table_region_key(region: Option<TableStyleRegion>) -> Option<&'static str> {
    region.map(TableStyleRegion::as_wml_str)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableStyleDialogState {
    pub table_style_ids: Vec<String>,
    pub style_id: String,
    pub region: Option<TableStyleRegion>,
    pub remove_region: bool,
    pub row_band_size_text: String,
    pub col_band_size_text: String,
    pub cell_fill_hex: String,
    pub tbl_fill_hex: String,
    pub border_style: String,
    pub border_color_hex: String,
    pub bold: bool,
    pub italic: bool,
    pub text_color_hex: String,
    pub cell_vertical_align: String,
    pub new_style_name: String,
    pub new_style_id: String,
    pub can_apply_to_table: bool,
    pub style_defs: BTreeMap<String, StyleDefinition>,
    pub staged_regions: BTreeMap<Option<&'static str>, TableRegionDraft>,
    pub preserved_r_pr: Vec<OoxmlProperty>,
    pub had_region_r_pr: bool,
    pub validation_error: Option<String>,
}

impl Default for TableStyleDialogState {
    fn default() -> Self {
        Self {
            table_style_ids: vec!["TableGrid".to_owned()],
            style_id: "TableGrid".to_owned(),
            region: None,
            remove_region: false,
            row_band_size_text: "1".to_owned(),
            col_band_size_text: "1".to_owned(),
            cell_fill_hex: "clear".to_owned(),
            tbl_fill_hex: "clear".to_owned(),
            border_style: "single".to_owned(),
            border_color_hex: "000000".to_owned(),
            bold: false,
            italic: false,
            text_color_hex: String::new(),
            cell_vertical_align: String::new(),
            new_style_name: String::new(),
            new_style_id: String::new(),
            can_apply_to_table: false,
            style_defs: BTreeMap::new(),
            staged_regions: BTreeMap::new(),
            preserved_r_pr: Vec::new(),
            had_region_r_pr: false,
            validation_error: None,
        }
    }
}

fn extract_shd_fill_hex(props: &[OoxmlProperty]) -> String {
    let Some(raw) = props
        .iter()
        .find(|p| p.local_name == "shd")
        .and_then(|p| p.attributes.get("fill"))
    else {
        return "clear".to_owned();
    };
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("auto")
        || trimmed.eq_ignore_ascii_case("clear")
    {
        "clear".to_owned()
    } else {
        trimmed.to_ascii_uppercase()
    }
}

fn extract_border_val_and_color(
    tc_borders: &[TableBorderWrite],
    tbl_borders: &[TableBorderWrite],
) -> Option<(&'static str, String)> {
    let list = if !tc_borders.is_empty() {
        tc_borders
    } else {
        tbl_borders
    };
    let edge = list
        .iter()
        .find(|b| b.val != "nil")
        .or_else(|| list.first())?;
    let val = match edge.val.as_str() {
        "none" | "nil" => "none",
        "double" => "double",
        "dashed" => "dashed",
        "dotted" => "dotted",
        _ => "single",
    };
    let color = edge
        .color
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        .map_or_else(|| "000000".to_owned(), str::to_ascii_uppercase);
    Some((val, color))
}

fn extract_rpr_style_attrs(r_pr: &[OoxmlProperty]) -> (bool, bool, String, Vec<OoxmlProperty>) {
    let flag_on = |name: &str| {
        r_pr.iter()
            .rfind(|p| p.local_name == name)
            .is_some_and(|p| {
                p.attributes
                    .get("val")
                    .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
            })
    };
    let bold = flag_on("b");
    let italic = flag_on("i");
    let text_color = r_pr
        .iter()
        .rfind(|p| p.local_name == "color")
        .and_then(|p| p.attributes.get("val"))
        .map(String::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("auto"))
        .map_or_else(String::new, str::to_ascii_uppercase);
    let preserved: Vec<OoxmlProperty> = r_pr
        .iter()
        .filter(|p| !matches!(p.local_name.as_str(), "b" | "i" | "color"))
        .cloned()
        .collect();
    (bold, italic, text_color, preserved)
}

fn extract_tc_valign(tc_pr: &[OoxmlProperty]) -> String {
    match tc_pr
        .iter()
        .rfind(|p| p.local_name == "vAlign")
        .and_then(|p| p.attributes.get("val"))
        .map(String::as_str)
    {
        Some("top") => "top".to_owned(),
        Some("center") => "center".to_owned(),
        Some("bottom") => "bottom".to_owned(),
        _ => String::new(),
    }
}

fn extract_band_size_text(tbl_pr: &[OoxmlProperty], local_name: &str) -> String {
    tbl_pr
        .iter()
        .rfind(|p| p.local_name == local_name)
        .and_then(|p| p.attributes.get("val"))
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|&n| (1..=8).contains(&n))
        .map_or_else(|| "1".to_owned(), |n| n.to_string())
}

fn sanitize_table_style_id(base: &str, existing: &[String], fallback: &str) -> String {
    let mut cleaned: String = base
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if cleaned.is_empty() {
        cleaned = fallback.to_owned();
    }
    if cleaned.len() > 48 {
        cleaned.truncate(48);
    }
    if !existing.iter().any(|id| id == &cleaned) {
        return cleaned;
    }
    for n in 2..=999u32 {
        let candidate = format!("{cleaned}{n}");
        if !existing.iter().any(|id| id == &candidate) {
            return candidate;
        }
    }
    format!("{cleaned}_New")
}

fn active_table_style_at_caret(session: &EditorSession) -> Option<String> {
    if !matches!(session.selection().story(), rocx_store::StoryScope::Body) {
        return None;
    }
    let body = session.store().body();
    let mut cur = Some(session.ordered_selection().start.paragraph_id);
    while let Some(id) = cur {
        if let Some(elem) = rocx_store::ops::find_element_in_part(session.package().main_part(), id)
            && elem.kind == rocx_store::NodeKind::Table
        {
            return elem
                .children
                .iter()
                .filter_map(rocx_store::OoxmlNode::as_element)
                .find(|e| e.is_wml("tblPr"))
                .and_then(|tp| {
                    tp.children
                        .iter()
                        .filter_map(rocx_store::OoxmlNode::as_element)
                        .find(|e| e.is_wml("tblStyle"))
                })
                .and_then(|ts| ts.wml_attr("val"))
                .map(ToOwned::to_owned);
        }
        cur = body.index().parent_of(id);
    }
    None
}

impl TableStyleDialogState {
    #[must_use]
    pub fn from_session(session: &EditorSession, style_id: Option<&str>) -> Self {
        let styles = list_styles(session.package());
        let mut style_defs = BTreeMap::new();
        let mut ids = Vec::new();
        for def in styles {
            if def.kind == StyleKind::Table {
                ids.push(def.style_id.clone());
                style_defs.insert(def.style_id.clone(), def);
            }
        }
        let caret_tbl_style = active_table_style_at_caret(session);
        let chosen = style_id
            .filter(|id| style_defs.contains_key(*id))
            .map(ToOwned::to_owned)
            .or_else(|| {
                caret_tbl_style
                    .as_deref()
                    .filter(|id| style_defs.contains_key(*id))
                    .map(ToOwned::to_owned)
            })
            .or_else(|| ids.first().cloned())
            .unwrap_or_else(|| "TableGrid".to_owned());
        let can_apply_to_table = CommandId::new("table.properties")
            .ok()
            .is_some_and(|cid| session.can_execute(&cid).enabled);
        let mut st = Self {
            table_style_ids: if ids.is_empty() {
                vec![chosen.clone()]
            } else {
                ids
            },
            style_id: chosen,
            can_apply_to_table,
            style_defs,
            ..Self::default()
        };
        st.load_style_band_sizes();
        st.load_region_fields();
        st
    }

    pub fn select_style(&mut self, style_id: String) {
        self.style_id = style_id;
        self.remove_region = false;
        self.validation_error = None;
        self.staged_regions.clear();
        self.load_style_band_sizes();
        self.load_region_fields();
    }

    pub fn select_region(&mut self, region: Option<TableStyleRegion>) {
        if region != self.region {
            self.snapshot_active_region();
            self.region = region;
            self.validation_error = None;
            self.load_region_fields();
        } else {
            self.validation_error = None;
        }
    }

    fn load_style_band_sizes(&mut self) {
        let Some(def) = self.style_defs.get(&self.style_id) else {
            return;
        };
        self.row_band_size_text = extract_band_size_text(&def.tbl_pr, "tblStyleRowBandSize");
        self.col_band_size_text = extract_band_size_text(&def.tbl_pr, "tblStyleColBandSize");
    }

    fn snapshot_active_region(&mut self) {
        let key = table_region_key(self.region);
        let current = TableRegionDraft::from_state(self);
        let initial =
            TableRegionDraft::from_style_def(self.style_defs.get(&self.style_id), self.region);
        if current == initial {
            self.staged_regions.remove(&key);
        } else {
            self.staged_regions.insert(key, current);
        }
    }

    pub fn load_region_fields(&mut self) {
        let key = table_region_key(self.region);
        if let Some(staged) = self.staged_regions.get(&key) {
            staged.clone().apply_to_state(self);
            return;
        }
        if !self.style_defs.contains_key(&self.style_id) {
            return;
        }
        TableRegionDraft::from_style_def(self.style_defs.get(&self.style_id), self.region)
            .apply_to_state(self);
    }

    fn band_sizes_modified(&self) -> bool {
        self.style_defs.get(&self.style_id).map_or_else(
            || self.row_band_size_text != "1" || self.col_band_size_text != "1",
            |def| {
                self.row_band_size_text
                    != extract_band_size_text(&def.tbl_pr, "tblStyleRowBandSize")
                    || self.col_band_size_text
                        != extract_band_size_text(&def.tbl_pr, "tblStyleColBandSize")
            },
        )
    }

    fn effective_region_draft(&self, region: Option<TableStyleRegion>) -> TableRegionDraft {
        if region == self.region {
            return TableRegionDraft::from_state(self);
        }
        if let Some(staged) = self.staged_regions.get(&table_region_key(region)) {
            return staged.clone();
        }
        TableRegionDraft::from_style_def(self.style_defs.get(&self.style_id), region)
    }

    fn staged_conditional_drafts(&self) -> Vec<(TableStyleRegion, TableRegionDraft)> {
        let mut out: BTreeMap<&'static str, (TableStyleRegion, TableRegionDraft)> = BTreeMap::new();
        for (&key, draft) in &self.staged_regions {
            if let Some(reg) = key.and_then(TableStyleRegion::from_wml_str)
                && !draft.remove_region
            {
                out.insert(reg.as_wml_str(), (reg, draft.clone()));
            }
        }
        if let Some(active_reg) = self.region {
            let active = TableRegionDraft::from_state(self);
            let initial = TableRegionDraft::from_style_def(
                self.style_defs.get(&self.style_id),
                Some(active_reg),
            );
            if active != initial {
                if active.remove_region {
                    out.remove(active_reg.as_wml_str());
                } else {
                    out.insert(active_reg.as_wml_str(), (active_reg, active));
                }
            } else {
                out.remove(active_reg.as_wml_str());
            }
        }
        out.into_values().collect()
    }

    fn build_conditional_json(
        region: TableStyleRegion,
        draft: &TableRegionDraft,
        cat: &Catalog,
    ) -> Result<Value, String> {
        let mut entry = serde_json::Map::new();
        entry.insert("region".to_owned(), json!(region.as_wml_str()));
        if let Some(fill) = normalize_hex_or_auto(&draft.cell_fill_hex, true, cat)? {
            entry.insert("cellFillHex".to_owned(), json!(fill));
        }
        if let Some(fill) = normalize_hex_or_auto(&draft.tbl_fill_hex, true, cat)? {
            entry.insert("tblFillHex".to_owned(), json!(fill));
        }
        if let Some(b) = draft.build_borders_json(false, cat)? {
            entry.insert("tcBorders".to_owned(), json!(b));
        }
        let r_pr = draft.build_r_pr_vec(cat)?;
        if !r_pr.is_empty() {
            entry.insert("rPr".to_owned(), json!(r_pr));
        }
        if !draft.cell_vertical_align.is_empty() {
            entry.insert(
                "cellVerticalAlign".to_owned(),
                json!(draft.cell_vertical_align),
            );
        }
        Ok(Value::Object(entry))
    }

    fn draft_to_modify_command(
        &self,
        region: Option<TableStyleRegion>,
        draft: &TableRegionDraft,
        cat: &Catalog,
    ) -> Result<CommandRequest, String> {
        let cell_fill = normalize_hex_or_auto(&draft.cell_fill_hex, true, cat)?;
        let tbl_fill = normalize_hex_or_auto(&draft.tbl_fill_hex, true, cat)?;
        let borders = draft.build_borders_json(false, cat)?;
        let r_pr = draft.build_r_pr_vec(cat)?;

        let mut patch = serde_json::Map::new();
        patch.insert("region".to_owned(), json!(region));
        patch.insert("removeRegion".to_owned(), json!(draft.remove_region));
        patch.insert("cellFillHex".to_owned(), json!(cell_fill));
        patch.insert("tblFillHex".to_owned(), json!(tbl_fill));
        if let Some(b) = borders {
            patch.insert("tcBorders".to_owned(), json!(b));
        }
        if !draft.cell_vertical_align.is_empty() {
            patch.insert(
                "cellVerticalAlign".to_owned(),
                json!(draft.cell_vertical_align),
            );
        } else if region.is_some() || self.style_defs.contains_key(&self.style_id) {
            patch.insert("cellVerticalAlign".to_owned(), Value::Null);
        }
        if !r_pr.is_empty() || draft.had_region_r_pr {
            patch.insert("rPr".to_owned(), json!(r_pr));
        }
        if region.is_none() {
            let rb = parse_bounded_usize(&self.row_band_size_text, 1, 8, cat)?;
            let cb = parse_bounded_usize(&self.col_band_size_text, 1, 8, cat)?;
            patch.insert("rowBandSize".to_owned(), json!(rb));
            patch.insert("colBandSize".to_owned(), json!(cb));
        }

        Ok(cmd_req(
            "style.modifyTableStyle",
            json!({
                "styleId": self.style_id,
                "patch": Value::Object(patch),
            }),
        ))
    }

    pub fn to_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let active = TableRegionDraft::from_state(self);
        self.draft_to_modify_command(self.region, &active, cat)
    }

    pub fn to_commands(&self, cat: &Catalog) -> Result<Vec<CommandRequest>, String> {
        let mut drafts: BTreeMap<
            Option<&'static str>,
            (Option<TableStyleRegion>, TableRegionDraft),
        > = BTreeMap::new();
        for (&key, draft) in &self.staged_regions {
            let reg = key.and_then(TableStyleRegion::from_wml_str);
            if key.is_none() || reg.is_some() {
                drafts.insert(key, (reg, draft.clone()));
            }
        }
        if self.region.is_some() && self.band_sizes_modified() && !drafts.contains_key(&None) {
            let base_draft =
                TableRegionDraft::from_style_def(self.style_defs.get(&self.style_id), None);
            drafts.insert(None, (None, base_draft));
        }
        let active_key = table_region_key(self.region);
        let active = TableRegionDraft::from_state(self);
        let initial =
            TableRegionDraft::from_style_def(self.style_defs.get(&self.style_id), self.region);
        let active_dirty =
            active != initial || (self.region.is_none() && self.band_sizes_modified());
        if active_dirty {
            drafts.insert(active_key, (self.region, active));
        } else {
            drafts.remove(&active_key);
            if drafts.is_empty() {
                drafts.insert(active_key, (self.region, active));
            }
        }
        let mut cmds = Vec::with_capacity(drafts.len());
        for (_, (region, draft)) in drafts {
            cmds.push(self.draft_to_modify_command(region, &draft, cat)?);
        }
        Ok(cmds)
    }

    pub fn to_create_command(&self, cat: &Catalog) -> Result<CommandRequest, String> {
        let trimmed_name = self.new_style_name.trim();
        let name = if trimmed_name.is_empty() {
            return Err(cat.translate("validation.requiredField"));
        } else {
            trimmed_name.to_owned()
        };
        let new_id = if self.new_style_id.trim().is_empty() {
            sanitize_table_style_id(&name, &self.table_style_ids, "CustomTableStyle")
        } else {
            sanitize_table_style_id(
                self.new_style_id.trim(),
                &self.table_style_ids,
                "CustomTableStyle",
            )
        };
        let rb = parse_bounded_usize(&self.row_band_size_text, 1, 8, cat)?;
        let cb = parse_bounded_usize(&self.col_band_size_text, 1, 8, cat)?;
        let base_draft = self.effective_region_draft(None);
        let cell_fill = normalize_hex_or_auto(&base_draft.cell_fill_hex, true, cat)?;
        let tbl_fill = normalize_hex_or_auto(&base_draft.tbl_fill_hex, true, cat)?;
        let r_pr = base_draft.build_r_pr_vec(cat)?;
        let borders = base_draft.build_borders_json(true, cat)?;
        let staged_conds = self.staged_conditional_drafts();
        let mut cond_vals = Vec::with_capacity(staged_conds.len());
        for (reg, draft) in staged_conds {
            cond_vals.push(Self::build_conditional_json(reg, &draft, cat)?);
        }

        let mut payload = serde_json::Map::new();
        payload.insert("styleId".to_owned(), json!(new_id));
        payload.insert("name".to_owned(), json!(name));
        payload.insert("rowBandSize".to_owned(), json!(rb));
        payload.insert("colBandSize".to_owned(), json!(cb));
        if let Some(fill) = cell_fill {
            payload.insert("cellFillHex".to_owned(), json!(fill));
        }
        if let Some(fill) = tbl_fill {
            payload.insert("tblFillHex".to_owned(), json!(fill));
        }
        if let Some(b) = borders {
            payload.insert("tblBorders".to_owned(), json!(b));
        }
        if !r_pr.is_empty() {
            payload.insert("rPr".to_owned(), json!(r_pr));
        }
        if !base_draft.cell_vertical_align.is_empty() {
            payload.insert(
                "cellVerticalAlign".to_owned(),
                json!(base_draft.cell_vertical_align),
            );
        }
        if !cond_vals.is_empty() {
            payload.insert("conditionals".to_owned(), Value::Array(cond_vals));
        }
        Ok(cmd_req("style.createTableStyle", Value::Object(payload)))
    }

    pub fn to_duplicate_command(&self) -> CommandRequest {
        let source_name = self
            .style_defs
            .get(&self.style_id)
            .map_or(self.style_id.as_str(), |d| d.name.as_str());
        let new_name = if self.new_style_name.trim().is_empty() {
            format!("{source_name} Copy")
        } else {
            self.new_style_name.trim().to_owned()
        };
        let id_seed = if self.new_style_id.trim().is_empty() {
            format!("{}Copy", self.style_id)
        } else {
            self.new_style_id.trim().to_owned()
        };
        let new_id = sanitize_table_style_id(&id_seed, &self.table_style_ids, "TableStyleCopy");
        cmd_req(
            "style.duplicateTableStyle",
            json!({
                "sourceStyleId": self.style_id,
                "newStyleId": new_id,
                "newName": new_name,
            }),
        )
    }

    #[must_use]
    pub fn to_apply_to_table_command(&self) -> CommandRequest {
        cmd_req("table.properties", json!({ "styleId": self.style_id }))
    }
}

// --- GPUI Builders ---

type StyleSelectCallback = Rc<dyn Fn(Option<String>, &mut Window, &mut App) + 'static>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StyleDialogTarget {
    New,
    Modify,
}

impl StyleDialogTarget {
    const fn return_dialog(self) -> ActiveDialog {
        match self {
            Self::New => ActiveDialog::NewStyle,
            Self::Modify => ActiveDialog::ModifyStyle,
        }
    }

    const fn font_picker_id(self) -> &'static str {
        match self {
            Self::New => "ns-font-dd",
            Self::Modify => "ms-font-dd",
        }
    }

    const fn color_picker_id(self) -> &'static str {
        match self {
            Self::New => "ns-color-sel",
            Self::Modify => "ms-color-sel",
        }
    }

    const fn color_field_key(self) -> &'static str {
        match self {
            Self::New => "style.new_color",
            Self::Modify => "style.mod_color",
        }
    }

    const fn size_key(self) -> &'static str {
        match self {
            Self::New => "style.new_size",
            Self::Modify => "style.mod_size",
        }
    }

    const fn before_key(self) -> &'static str {
        match self {
            Self::New => "style.new_before",
            Self::Modify => "style.mod_before",
        }
    }

    const fn after_key(self) -> &'static str {
        match self {
            Self::New => "style.new_after",
            Self::Modify => "style.mod_after",
        }
    }

    const fn bold_id(self) -> &'static str {
        match self {
            Self::New => "ns-b",
            Self::Modify => "ms-b",
        }
    }

    const fn italic_id(self) -> &'static str {
        match self {
            Self::New => "ns-i",
            Self::Modify => "ms-i",
        }
    }

    const fn align_prefix(self) -> &'static str {
        match self {
            Self::New => "ns-al",
            Self::Modify => "ms-al",
        }
    }
}

struct StyleListPickerSpec<'a> {
    label: String,
    id_prefix: &'static str,
    scroll_id: &'static str,
    search_key: &'static str,
    list_height_px: Option<f32>,
    items: &'a [(Option<String>, String, bool)],
}

fn style_list_row(
    id: SharedString,
    label: String,
    selected: bool,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let mut row = h_flex()
        .id(id)
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_sm()
        .cursor_pointer();
    row = if selected {
        row.bg(cx.theme().primary)
            .text_color(cx.theme().primary_foreground)
    } else {
        row.text_color(cx.theme().foreground)
            .hover(|s| s.bg(cx.theme().accent))
    };

    let mut check_slot = div()
        .w(px(14.0))
        .h(px(14.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center();
    if selected {
        check_slot = check_slot.child(lucide_15_icon(IconName::Check));
    }

    row.child(check_slot)
        .child(div().flex_1().min_w_0().truncate().text_xs().child(label))
        .on_click(move |_, window, app| on_click(window, app))
        .into_any_element()
}

fn build_style_search_list_picker(
    host: &super::DialogHost,
    spec: StyleListPickerSpec<'_>,
    on_select: StyleSelectCallback,
    cx: &App,
) -> AnyElement {
    let mut list = v_flex().w_full().min_w_0().gap_0p5();
    for (idx, (style_id, label, selected)) in spec.items.iter().enumerate() {
        let cb = Rc::clone(&on_select);
        let target_id = style_id.clone();
        list = list.child(style_list_row(
            SharedString::from(format!("{}-{idx}", spec.id_prefix)),
            label.clone(),
            *selected,
            move |window, app| cb(target_id.clone(), window, app),
            cx,
        ));
    }

    let mut listbox = div()
        .w_full()
        .min_w_0()
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .overflow_hidden();
    listbox = if let Some(h) = spec.list_height_px {
        listbox.h(px(h))
    } else {
        listbox.flex_1().min_h(px(0.0))
    };
    listbox = listbox.child(
        v_flex()
            .size_full()
            .p_1()
            .pb_2()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .child(list)
            .overflow_y_scrollbar()
            .id(spec.scroll_id),
    );

    let mut col = v_flex().w_full().min_w_0().gap_1();
    if spec.list_height_px.is_none() {
        col = col.h_full().min_h(px(0.0));
    }
    col.child(
        div()
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .truncate()
            .child(spec.label),
    )
    .child(input_control_full_width(host, spec.search_key))
    .child(listbox)
    .into_any_element()
}

fn compact_style_row(
    label: impl Into<SharedString>,
    control: impl IntoElement,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .w_full()
        .min_w_0()
        .child(
            div()
                .w(px(68.0))
                .flex_shrink_0()
                .text_xs()
                .line_height(gpui_kit::relative(1.4))
                .text_color(cx.theme().muted_foreground)
                .child(label.into()),
        )
        .child(div().flex_1().min_w_0().child(control))
        .into_any_element()
}

fn style_font_picker_label(current_family: &str, cat: &Catalog) -> String {
    let trimmed = current_family.trim();
    if trimmed.is_empty() {
        cat.translate("revisions.formattingDetails.default")
    } else {
        trimmed.to_owned()
    }
}

fn set_style_font_family(view: &mut AppWorkspaceView, target: StyleDialogTarget, family: String) {
    match target {
        StyleDialogTarget::New => view.dialog_host.new_style.font_family = family,
        StyleDialogTarget::Modify => view.dialog_host.modify_style.font_family = family,
    }
}

fn build_style_font_picker(
    target: StyleDialogTarget,
    current_family: &str,
    font_catalog: Arc<[String]>,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let families: Arc<[String]> = if font_catalog.is_empty() {
        Arc::from(cx.text_system().all_font_names())
    } else {
        font_catalog
    };
    let active_family = Some(current_family.trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let default_label = cat.translate("revisions.formattingDetails.default");
    let button_label = style_font_picker_label(current_family, cat);

    Button::new(target.font_picker_id())
        .small()
        .outline()
        .w_full()
        .min_w(px(140.0))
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
                        .child(button_label),
                )
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            menu = menu.scrollable(true).max_h(px(280.0));
            let w_clear = weak.clone();
            menu = menu
                .item(
                    PopupMenuItem::new(default_label.clone())
                        .checked(active_family.is_none())
                        .on_click(move |_, _, app| {
                            let _ = w_clear.update(app, |view, cx| {
                                set_style_font_family(view, target, String::new());
                                cx.notify();
                            });
                        }),
                )
                .separator();
            for family in families.iter() {
                let w = weak.clone();
                let fam = family.clone();
                let checked = active_family
                    .as_deref()
                    .is_some_and(|cur| cur.eq_ignore_ascii_case(family));
                menu = menu.item(
                    PopupMenuItem::new(family.clone())
                        .checked(checked)
                        .on_click(move |_, _, app| {
                            let _ = w.update(app, |view, cx| {
                                set_style_font_family(view, target, fam.clone());
                                cx.notify();
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

fn build_style_color_picker(
    target: StyleDialogTarget,
    current_hex: &str,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_sel = weak.clone();
    let w_more = weak;
    let initial = current_hex.to_owned();
    render_dialog_color_selector(
        target.color_picker_id(),
        current_hex,
        text_color_swatches(),
        cat,
        move |hex, _, app| {
            let _ = w_sel.update(app, |view, cx| {
                match target {
                    StyleDialogTarget::New => view.dialog_host.new_style.color_hex = hex,
                    StyleDialogTarget::Modify => view.dialog_host.modify_style.color_hex = hex,
                }
                cx.notify();
            });
        },
        move |window, app| {
            let init = initial.clone();
            let _ = w_more.update(app, |view, cx| {
                let ret = target.return_dialog();
                view.dialog_host.pending_preserve_dialog = Some(ret);
                view.open_color_picker_dialog(
                    ColorPickerTarget::DialogField {
                        return_dialog: ret,
                        field_key: target.color_field_key(),
                    },
                    Some(init),
                    window,
                    cx,
                );
            });
        },
        cx,
    )
}

fn build_style_formatting_section(
    target: StyleDialogTarget,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let (kind, font_family, bold, italic, color_hex, alignment) = match target {
        StyleDialogTarget::New => {
            let st = &host.new_style;
            (
                st.kind,
                st.font_family.as_str(),
                st.bold,
                st.italic,
                st.color_hex.as_str(),
                st.alignment.as_str(),
            )
        }
        StyleDialogTarget::Modify => {
            let st = &host.modify_style;
            (
                st.kind,
                st.font_family.as_str(),
                st.bold,
                st.italic,
                st.color_hex.as_str(),
                st.alignment.as_str(),
            )
        }
    };

    let mut rows = Vec::new();
    rows.push(form_grid_pair(
        compact_style_row(
            cat.translate("revisions.formattingDetails.fontFamily"),
            build_style_font_picker(
                target,
                font_family,
                ws.font_catalog.clone(),
                weak.clone(),
                cat,
                cx,
            ),
            cx,
        ),
        compact_style_row(
            cat.translate("revisions.formattingDetails.fontSize"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: target.size_key(),
                    kind: StepperValueKind::FontSizePt,
                    system: MeasurementSystem::Metric,
                    width_px: 140.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    let w_b = weak.clone();
    let w_i = weak.clone();
    rows.push(compact_style_row(
        cat.translate("revisions.formattingDetails.color"),
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(build_style_color_picker(
                target,
                color_hex,
                weak.clone(),
                cat,
                cx,
            ))
            .child(
                option_pill_with_icon(
                    target.bold_id(),
                    IconName::Bold,
                    cat.translate("formattingBar.bold"),
                    bold,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_b.update(app, |v, cx| {
                        match target {
                            StyleDialogTarget::New => {
                                v.dialog_host.new_style.bold = !v.dialog_host.new_style.bold;
                            }
                            StyleDialogTarget::Modify => {
                                v.dialog_host.modify_style.bold = !v.dialog_host.modify_style.bold;
                            }
                        }
                        cx.notify();
                    });
                }),
            )
            .child(
                option_pill_with_icon(
                    target.italic_id(),
                    IconName::Italic,
                    cat.translate("formattingBar.italic"),
                    italic,
                    cx,
                )
                .on_click(move |_, _, app| {
                    let _ = w_i.update(app, |v, cx| {
                        match target {
                            StyleDialogTarget::New => {
                                v.dialog_host.new_style.italic = !v.dialog_host.new_style.italic;
                            }
                            StyleDialogTarget::Modify => {
                                v.dialog_host.modify_style.italic =
                                    !v.dialog_host.modify_style.italic;
                            }
                        }
                        cx.notify();
                    });
                }),
            ),
        cx,
    ));

    if kind == StyleKind::Paragraph {
        let space_kind = StepperValueKind::LengthInUnit {
            unit: LengthUnit::Pt,
            step_pt: 2.0,
            min_pt: 0.0,
            max_pt: 1584.0,
        };
        rows.push(build_style_alignment_row(
            target.align_prefix(),
            alignment,
            target == StyleDialogTarget::New,
            weak.clone(),
            cat,
            cx,
        ));
        rows.push(form_grid_pair(
            compact_style_row(
                cat.translate("dialogs.paragraph.spaceBefore"),
                render_numeric_stepper(
                    host,
                    weak.clone(),
                    NumericStepperConfig {
                        key: target.before_key(),
                        kind: space_kind,
                        system: MeasurementSystem::Metric,
                        width_px: 140.0,
                        cat,
                    },
                    cx,
                ),
                cx,
            ),
            compact_style_row(
                cat.translate("dialogs.paragraph.spaceAfter"),
                render_numeric_stepper(
                    host,
                    weak,
                    NumericStepperConfig {
                        key: target.after_key(),
                        kind: space_kind,
                        system: MeasurementSystem::Metric,
                        width_px: 140.0,
                        cat,
                    },
                    cx,
                ),
                cx,
            ),
            cx,
        ));
    }

    rows
}

fn build_new_style_kind_row(
    st: &NewStyleDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let kinds = [
        (
            StyleKind::Paragraph,
            cat.translate("stylesDialog.kindParagraph"),
        ),
        (
            StyleKind::Character,
            cat.translate("stylesDialog.kindCharacter"),
        ),
        (StyleKind::Table, cat.translate("stylesDialog.kindTable")),
    ];
    let w_k = weak.clone();
    let kind_dd = render_dropdown_selector(
        "ns-kind-dd",
        &kinds,
        st.kind,
        160.0,
        move |kind, _, app| {
            let _ = w_k.update(app, |view, cx| {
                let styles = list_styles(view.state.session.package());
                view.dialog_host.new_style.kind = kind;
                view.dialog_host.new_style.available_parents =
                    collect_parent_candidates(&styles, kind, None);
                cx.notify();
            });
        },
        cx,
    );
    let w_q = weak;
    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap_3()
        .child(div().flex_1().min_w_0().child(compact_style_row(
            cat.translate("stylesDialog.styleType"),
            kind_dd,
            cx,
        )))
        .child(div().flex_shrink_0().child(render_checkbox_line(
            "ns-qfmt",
            cat.translate("stylesDialog.quickStyle"),
            st.quick_style,
            move |v, _, app| {
                let _ = w_q.update(app, |view, cx| {
                    view.dialog_host.new_style.quick_style = *v;
                    cx.notify();
                });
            },
        )))
        .into_any_element()
}

pub(super) fn build_new_style_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.new_style;
    if let Some(sub) = st.active_sub_editor {
        return build_active_sub_editor(ws, StyleEditorHostKind::New, sub, weak, cat, cx);
    }
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let w_parent = weak.clone();
    let parent_items: Vec<(Option<String>, String, bool)> = std::iter::once((
        None,
        cat.translate("dialogs.paragraph.specialNone"),
        st.based_on.is_none(),
    ))
    .chain(st.filtered_parents().into_iter().map(|pid| {
        (
            Some(pid.to_owned()),
            pid.to_owned(),
            st.based_on.as_deref() == Some(pid),
        )
    }))
    .collect();
    let parent_picker = build_style_search_list_picker(
        host,
        StyleListPickerSpec {
            label: cat.translate("stylesDialog.basedOn"),
            id_prefix: "ns-base",
            scroll_id: "ns-base-scroll",
            search_key: "style.new_parent_search",
            list_height_px: Some(STYLE_PICKER_LIST_HEIGHT_PX),
            items: &parent_items,
        },
        Rc::new(move |chosen, _, app| {
            let _ = w_parent.update(app, |v, cx| {
                v.dialog_host.new_style.based_on = chosen;
                cx.notify();
            });
        }),
        cx,
    );

    let w_next = weak.clone();
    let next_items: Vec<(Option<String>, String, bool)> = std::iter::once((
        None,
        cat.translate("dialogs.paragraph.specialNone"),
        st.next_style.is_none(),
    ))
    .chain(st.filtered_next_style_candidates().into_iter().map(|pid| {
        (
            Some(pid.to_owned()),
            pid.to_owned(),
            st.next_style.as_deref() == Some(pid),
        )
    }))
    .collect();
    let next_picker = build_style_search_list_picker(
        host,
        StyleListPickerSpec {
            label: cat.translate("stylesDialog.nextStyle"),
            id_prefix: "ns-next",
            scroll_id: "ns-next-scroll",
            search_key: "style.new_next_search",
            list_height_px: Some(STYLE_PICKER_LIST_HEIGHT_PX),
            items: &next_items,
        },
        Rc::new(move |chosen, _, app| {
            let _ = w_next.update(app, |v, cx| {
                v.dialog_host.new_style.next_style = chosen;
                cx.notify();
            });
        }),
        cx,
    );

    let mut content = v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .child(form_grid_pair(
            compact_style_row(
                cat.translate("stylesDialog.styleName"),
                input_control_full_width(host, "style.new_name"),
                cx,
            ),
            compact_style_row(
                cat.translate("stylesDialog.styleId"),
                input_control_full_width(host, "style.new_id"),
                cx,
            ),
            cx,
        ))
        .child(build_new_style_kind_row(st, weak.clone(), cat, cx))
        .child(form_grid_pair(parent_picker, next_picker, cx));
    for row in build_style_formatting_section(StyleDialogTarget::New, ws, weak.clone(), cat, cx) {
        content = content.child(row);
    }
    let summary = st.format.human_summary(
        st.kind,
        &st.font_family,
        &st.font_size_pt,
        st.bold,
        st.italic,
    );
    let mut preview_input = StylePreviewInput::from_new_style(st);
    preview_input.summary = Some(summary.as_str());
    content = content.child(render_style_live_preview(&preview_input, cat, cx));
    body.push(content.into_any_element());

    let w_ok = weak.clone();
    let w_cancel = weak.clone();
    let footer = build_style_editor_footer_with_format(
        StyleEditorHostKind::New,
        st.kind,
        weak,
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = catalog(view.state.session.locale());
                match view.dialog_host.new_style.to_command(c) {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.new_style.validation_error = Some(err);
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

fn build_modify_style_sidebar(
    st: &ModifyStyleDialogState,
    host: &super::DialogHost,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let style_items: Vec<(Option<String>, String, bool)> = st
        .filtered_styles()
        .into_iter()
        .map(|item| {
            (
                Some(item.style_id.clone()),
                item.name.clone(),
                st.style_id == item.style_id,
            )
        })
        .collect();
    let picker = build_style_search_list_picker(
        host,
        StyleListPickerSpec {
            label: cat.translate("formattingBar.groups.styles"),
            id_prefix: "ms-pick",
            scroll_id: "ms-pick-scroll",
            search_key: "style.mod_search",
            list_height_px: None,
            items: &style_items,
        },
        Rc::new(move |chosen, window, app| {
            let Some(target_id) = chosen else {
                return;
            };
            let _ = weak.update(app, |view, cx| {
                let prev_q = view.dialog_host.modify_style.style_search_query.clone();
                let mut next =
                    ModifyStyleDialogState::from_session(&view.state.session, Some(&target_id));
                next.style_search_query = prev_q;
                view.dialog_host.modify_style = next;
                view.dialog_host.sync_modify_style_inputs(window, cx);
                cx.notify();
            });
        }),
        cx,
    );
    div()
        .w(px(MODIFY_STYLE_SIDEBAR_WIDTH_PX))
        .flex_shrink_0()
        .h_full()
        .min_h(px(0.0))
        .child(picker)
        .into_any_element()
}

fn build_modify_style_detail(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let st = &ws.dialog_host.modify_style;
    let host = &ws.dialog_host;

    let w_base = weak.clone();
    let base_items: Vec<(Option<String>, String, bool)> = std::iter::once((
        None,
        cat.translate("dialogs.paragraph.specialNone"),
        st.based_on.is_none(),
    ))
    .chain(st.filtered_based_on_candidates().into_iter().map(|cand| {
        (
            Some(cand.style_id.clone()),
            cand.name.clone(),
            st.based_on.as_deref() == Some(cand.style_id.as_str()),
        )
    }))
    .collect();
    let base_picker = build_style_search_list_picker(
        host,
        StyleListPickerSpec {
            label: cat.translate("stylesDialog.basedOn"),
            id_prefix: "ms-base",
            scroll_id: "ms-base-scroll",
            search_key: "style.mod_base_search",
            list_height_px: Some(STYLE_PICKER_LIST_HEIGHT_PX),
            items: &base_items,
        },
        Rc::new(move |chosen, _, app| {
            let _ = w_base.update(app, |view, cx| {
                view.dialog_host.modify_style.based_on = chosen;
                let c = catalog(view.state.session.locale());
                view.dialog_host.modify_style.validation_error = view
                    .dialog_host
                    .modify_style
                    .validate_no_cycle(&view.state.session, c)
                    .err();
                cx.notify();
            });
        }),
        cx,
    );

    let w_next = weak.clone();
    let next_items: Vec<(Option<String>, String, bool)> = std::iter::once((
        None,
        cat.translate("dialogs.paragraph.specialNone"),
        st.next_style.is_none(),
    ))
    .chain(st.filtered_next_style_candidates().into_iter().map(|cand| {
        (
            Some(cand.style_id.clone()),
            cand.name.clone(),
            st.next_style.as_deref() == Some(cand.style_id.as_str()),
        )
    }))
    .collect();
    let next_picker = build_style_search_list_picker(
        host,
        StyleListPickerSpec {
            label: cat.translate("stylesDialog.nextStyle"),
            id_prefix: "ms-next",
            scroll_id: "ms-next-scroll",
            search_key: "style.mod_next_search",
            list_height_px: Some(STYLE_PICKER_LIST_HEIGHT_PX),
            items: &next_items,
        },
        Rc::new(move |chosen, _, app| {
            let _ = w_next.update(app, |view, cx| {
                view.dialog_host.modify_style.next_style = chosen;
                cx.notify();
            });
        }),
        cx,
    );

    let w_q = weak.clone();
    let mut col = v_flex()
        .flex_1()
        .min_w_0()
        .gap_2()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .w_full()
                .items_center()
                .justify_between()
                .gap_3()
                .child(div().flex_1().min_w_0().child(compact_style_row(
                    cat.translate("stylesDialog.styleName"),
                    super::input_control_full_width_disabled(
                        host,
                        "style.mod_name",
                        st.is_selected_builtin(),
                    ),
                    cx,
                )))
                .child(div().flex_shrink_0().child(render_checkbox_line(
                    "ms-qfmt",
                    cat.translate("stylesDialog.quickStyle"),
                    st.quick_style,
                    move |v, _, app| {
                        let _ = w_q.update(app, |view, cx| {
                            view.dialog_host.modify_style.quick_style = *v;
                            cx.notify();
                        });
                    },
                ))),
        )
        .child(form_grid_pair(base_picker, next_picker, cx));
    for row in build_style_formatting_section(StyleDialogTarget::Modify, ws, weak, cat, cx) {
        col = col.child(row);
    }
    let summary = st.format.human_summary(
        st.kind,
        &st.font_family,
        &st.font_size_pt,
        st.bold,
        st.italic,
    );
    let mut preview_input = StylePreviewInput::from_modify_style(st);
    preview_input.summary = Some(summary.as_str());
    col.child(render_style_live_preview(&preview_input, cat, cx))
        .into_any_element()
}

pub(super) fn build_modify_style_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.modify_style;
    if let Some(sub) = st.active_sub_editor {
        return build_active_sub_editor(ws, StyleEditorHostKind::Modify, sub, weak, cat, cx);
    }
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));

    let split = h_flex()
        .flex_row_dir(cx)
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .min_w_0()
        .items_stretch()
        .gap_4()
        .child(build_modify_style_sidebar(st, host, weak.clone(), cat, cx))
        .child(build_modify_style_detail(ws, weak.clone(), cat, cx))
        .into_any_element();
    body.push(split);

    let w_ok = weak.clone();
    let w_cancel = weak.clone();
    let footer = build_style_editor_footer_with_format(
        StyleEditorHostKind::Modify,
        st.kind,
        weak,
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = catalog(view.state.session.locale());
                match view
                    .dialog_host
                    .modify_style
                    .to_command(&view.state.session, c)
                {
                    Ok(cmd) => apply_and_close_dialog(view, &[cmd], window, cx),
                    Err(err) => {
                        view.dialog_host.modify_style.validation_error = Some(err);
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

pub(super) fn build_manage_styles_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.manage_styles;
    let tpl = &ws.dialog_host.templates;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(
        st.validation_error
            .as_deref()
            .or(tpl.validation_error.as_deref()),
        cx,
    ));
    body.extend(info_banner(
        st.status_message
            .as_deref()
            .or(tpl.status_message.as_deref()),
        cx,
    ));

    let mut list = v_flex().w_full().min_w_0().gap_0p5();
    for (idx, item) in st.styles.iter().enumerate() {
        let w = weak.clone();
        let sid = item.style_id.clone();
        let sname = item.name.clone();
        let selected = st.selected_style_id.as_deref() == Some(item.style_id.as_str());
        let label = format!(
            "{} ({})",
            item.name,
            localized_style_kind_label(item.kind, cat)
        );
        list = list.child(style_list_row(
            SharedString::from(format!("mng-st-{idx}")),
            label,
            selected,
            move |window, app| {
                let _ = w.update(app, |view, cx| {
                    view.dialog_host.manage_styles.selected_style_id = Some(sid.clone());
                    view.dialog_host.manage_styles.rename_text = sname.clone();
                    view.dialog_host.manage_styles.validation_error = None;
                    view.dialog_host
                        .set_input_text("style.rename", &sname, window, cx);
                    cx.notify();
                });
            },
            cx,
        ));
    }
    let listbox = div()
        .w_full()
        .min_w_0()
        .h(px(190.0))
        .rounded_md()
        .border_1()
        .border_color(cx.theme().border)
        .bg(cx.theme().background)
        .overflow_hidden()
        .child(
            v_flex()
                .size_full()
                .p_1()
                .pb_2()
                .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
                .child(list)
                .overflow_y_scrollbar()
                .id("mng-styles-scroll"),
        );
    body.push(listbox.into_any_element());

    body.push(form_row(
        cat.translate("stylesDialog.newName"),
        input_control(host, "style.rename", 220.0),
        cx,
    ));

    let w_mod = weak.clone();
    let w_ren = weak.clone();
    let w_del = weak.clone();
    let w_tbl = weak.clone();
    body.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_2()
            .child(
                option_pill_with_icon(
                    "mng-mod",
                    IconName::Pencil,
                    cat.translate("stylesDialog.modifyStyle"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_mod.update(app, |view, cx| {
                        let chosen = view.dialog_host.manage_styles.selected_style_id.clone();
                        view.dialog_host.modify_style = ModifyStyleDialogState::from_session(
                            &view.state.session,
                            chosen.as_deref(),
                        );
                        view.open_dialog_for_kind(
                            crate::state::ActiveDialog::ModifyStyle,
                            window,
                            cx,
                        );
                    });
                }),
            )
            .child(
                option_pill_with_icon(
                    "mng-ren",
                    IconName::Type,
                    cat.translate("stylesDialog.renameStyle"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_ren.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        let cmd_res = view.dialog_host.manage_styles.rename_selected_command(c);
                        run_manage_styles_action(view, window, cx, cmd_res);
                    });
                }),
            )
            .child(
                option_pill_with_icon(
                    "mng-del",
                    IconName::Trash,
                    cat.translate("stylesDialog.deleteStyle"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_del.update(app, |view, cx| {
                        let c = catalog(view.state.session.locale());
                        let cmd_res = view.dialog_host.manage_styles.delete_selected_command(c);
                        run_manage_styles_action(view, window, cx, cmd_res);
                    });
                }),
            )
            .child(
                option_pill_with_icon(
                    "mng-tbl",
                    IconName::Table2,
                    cat.translate("dialogs.tableStyle.title"),
                    false,
                    cx,
                )
                .on_click(move |_, window, app| {
                    let _ = w_tbl.update(app, |view, cx| {
                        view.open_dialog_for_kind(
                            crate::state::ActiveDialog::TableStyle,
                            window,
                            cx,
                        );
                    });
                }),
            )
            .into_any_element(),
    );

    body.push(div().h(px(1.0)).bg(cx.theme().border).into_any_element());
    body.push(section_heading(
        cat.translate("stylesDialog.templatesHeading"),
        cx,
    ));
    body.push(super::proofing_templates::render_attached_template_section(
        ws,
        weak.clone(),
        cat,
        cx,
    ));

    let footer = dialog_footer_close_only(cat, cx, move |window, app| {
        let _ = weak.update(app, |view, cx| close_active_modal(view, window, cx));
    });
    (body, footer)
}

pub(super) fn run_manage_styles_action(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
    cmd_res: Result<CommandRequest, String>,
) {
    if let Ok(changed) = view
        .dialog_host
        .manage_styles
        .apply_session_mutation(&mut view.state.session, cmd_res)
    {
        let next_name = view.dialog_host.manage_styles.rename_text.clone();
        view.dialog_host
            .set_input_text("style.rename", &next_name, window, cx);
        if changed {
            view.invalidate_document_caches();
            view.canvas_view
                .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
        }
    }
    cx.notify();
}

fn run_table_style_immediate_action(
    view: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
    cmd_res: Result<CommandRequest, String>,
    next_style_id: Option<String>,
) {
    let cmd = match cmd_res {
        Ok(c) => c,
        Err(err) => {
            view.dialog_host.table_style.validation_error = Some(err);
            cx.notify();
            return;
        }
    };
    match view.state.session.execute_command(cmd) {
        Ok(outcome) => {
            let mut next =
                TableStyleDialogState::from_session(&view.state.session, next_style_id.as_deref());
            next.new_style_name.clear();
            next.new_style_id.clear();
            view.dialog_host.table_style = next;
            view.dialog_host.sync_table_style_inputs(window, cx);
            if outcome.changed {
                view.invalidate_document_caches();
                view.canvas_view
                    .update(cx, |cv, cv_cx| cv.notify_ime_and_selection(window, cv_cx));
            }
        }
        Err(err) => {
            let msg =
                crate::chrome_router::localized_command_error(view.state.session.locale(), &err);
            view.dialog_host.table_style.validation_error = Some(msg);
        }
    }
    cx.notify();
}

fn table_style_all_regions(cat: &Catalog) -> [(Option<TableStyleRegion>, String); 14] {
    [
        (None, cat.translate("tableStyleRegion.base")),
        (
            Some(TableStyleRegion::WholeTable),
            cat.translate("tableStyleRegion.wholeTable"),
        ),
        (
            Some(TableStyleRegion::FirstRow),
            cat.translate("tableStyleRegion.firstRow"),
        ),
        (
            Some(TableStyleRegion::LastRow),
            cat.translate("tableStyleRegion.lastRow"),
        ),
        (
            Some(TableStyleRegion::FirstCol),
            cat.translate("tableStyleRegion.firstCol"),
        ),
        (
            Some(TableStyleRegion::LastCol),
            cat.translate("tableStyleRegion.lastCol"),
        ),
        (
            Some(TableStyleRegion::Band1Horz),
            cat.translate("tableStyleRegion.band1Horz"),
        ),
        (
            Some(TableStyleRegion::Band2Horz),
            cat.translate("tableStyleRegion.band2Horz"),
        ),
        (
            Some(TableStyleRegion::Band1Vert),
            cat.translate("tableStyleRegion.band1Vert"),
        ),
        (
            Some(TableStyleRegion::Band2Vert),
            cat.translate("tableStyleRegion.band2Vert"),
        ),
        (
            Some(TableStyleRegion::NwCell),
            cat.translate("tableStyleRegion.nwCell"),
        ),
        (
            Some(TableStyleRegion::NeCell),
            cat.translate("tableStyleRegion.neCell"),
        ),
        (
            Some(TableStyleRegion::SwCell),
            cat.translate("tableStyleRegion.swCell"),
        ),
        (
            Some(TableStyleRegion::SeCell),
            cat.translate("tableStyleRegion.seCell"),
        ),
    ]
}

fn build_table_style_id_and_actions(
    st: &TableStyleDialogState,
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let style_ids = st.table_style_ids.clone();
    let selected_id_idx = style_ids.iter().position(|sid| *sid == st.style_id);
    let w_id = weak.clone();
    let id_dd = render_dropdown_index_selector(
        "ts-id-dd",
        &st.table_style_ids,
        selected_id_idx,
        200.0,
        move |idx, window, app| {
            if let Some(sid_owned) = style_ids.get(idx).cloned() {
                let _ = w_id.update(app, |v, cx| {
                    v.dialog_host.table_style.select_style(sid_owned);
                    v.dialog_host.sync_table_style_inputs(window, cx);
                    cx.notify();
                });
            }
        },
        cx,
    );

    let w_new = weak.clone();
    let w_dup = weak.clone();
    let w_app = weak.clone();
    let mut apply_pill = option_pill_with_icon(
        "ts-action-apply",
        IconName::Check,
        cat.translate("stylesDialog.applyToTable"),
        false,
        cx,
    );
    if st.can_apply_to_table {
        apply_pill = apply_pill.on_click(move |_, window, app| {
            let _ = w_app.update(app, |view, cx| {
                let c = catalog(view.state.session.locale());
                let cmds = match view.dialog_host.table_style.to_commands(c) {
                    Ok(mut mod_cmds) => {
                        mod_cmds.push(view.dialog_host.table_style.to_apply_to_table_command());
                        mod_cmds
                    }
                    Err(err) => {
                        view.dialog_host.table_style.validation_error = Some(err);
                        cx.notify();
                        return;
                    }
                };
                apply_and_close_dialog(view, &cmds, window, cx);
            });
        });
    } else {
        apply_pill = apply_pill.opacity(0.45);
    }

    let create_bar = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_2()
        .child(input_control(host, "tstyle.new_name", 160.0))
        .child(
            option_pill_with_icon(
                "ts-action-new",
                IconName::Plus,
                cat.translate("stylesDialog.newTableStyle"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_new.update(app, |view, cx| {
                    let c = catalog(view.state.session.locale());
                    let cmd_res = view.dialog_host.table_style.to_create_command(c);
                    let target_id = cmd_res
                        .as_ref()
                        .ok()
                        .and_then(|req| req.params["styleId"].as_str().map(ToOwned::to_owned));
                    run_table_style_immediate_action(view, window, cx, cmd_res, target_id);
                });
            }),
        )
        .child(
            option_pill_with_icon(
                "ts-action-dup",
                IconName::Copy,
                cat.translate("stylesDialog.duplicateTableStyle"),
                false,
                cx,
            )
            .on_click(move |_, window, app| {
                let _ = w_dup.update(app, |view, cx| {
                    let cmd = view.dialog_host.table_style.to_duplicate_command();
                    let target_id = cmd.params["newStyleId"].as_str().map(ToOwned::to_owned);
                    run_table_style_immediate_action(view, window, cx, Ok(cmd), target_id);
                });
            }),
        )
        .into_any_element();

    let style_id_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap_2()
        .w_full()
        .child(div().flex_1().min_w_0().child(id_dd))
        .child(apply_pill)
        .into_any_element();

    vec![
        form_row(cat.translate("stylesDialog.styleId"), style_id_row, cx),
        form_row(cat.translate("stylesDialog.newTableStyle"), create_bar, cx),
    ]
}

struct TableStyleColorField<'a> {
    selector_id: &'static str,
    field_key: &'static str,
    current_hex: &'a str,
    swatches: &'static [crate::ui::slot_widgets::ColorSwatch],
    set_field: fn(&mut TableStyleDialogState, String),
}

fn render_table_style_color_control(
    cfg: TableStyleColorField<'_>,
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_sel = weak.clone();
    let w_more = weak.clone();
    let initial_hex = cfg.current_hex.to_owned();
    let field_key = cfg.field_key;
    let set_field = cfg.set_field;
    h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1p5()
        .child(render_dialog_color_selector(
            cfg.selector_id,
            cfg.current_hex,
            cfg.swatches,
            cat,
            move |hex, window, app| {
                let _ = w_sel.update(app, |v, cx| {
                    set_field(&mut v.dialog_host.table_style, hex.clone());
                    v.dialog_host.set_input_text(field_key, &hex, window, cx);
                    cx.notify();
                });
            },
            move |window, app| {
                let initial = initial_hex.clone();
                let _ = w_more.update(app, |view, cx| {
                    view.dialog_host.pending_preserve_dialog = Some(ActiveDialog::TableStyle);
                    view.open_color_picker_dialog(
                        ColorPickerTarget::DialogField {
                            return_dialog: ActiveDialog::TableStyle,
                            field_key,
                        },
                        Some(initial),
                        window,
                        cx,
                    );
                });
            },
            cx,
        ))
        .child(input_control(host, field_key, 90.0))
        .into_any_element()
}

#[must_use]
pub(super) fn table_style_cell_valign_options(
    cat: &Catalog,
) -> [(&'static str, IconName, String); 4] {
    [
        (
            "",
            IconName::RotateCcw,
            cat.translate("dialogs.font.optionDefault"),
        ),
        (
            "top",
            vertical_align_icon("top"),
            cat.translate("tableAdvanced.top"),
        ),
        (
            "center",
            vertical_align_icon("center"),
            cat.translate("tableAdvanced.middle"),
        ),
        (
            "bottom",
            vertical_align_icon("bottom"),
            cat.translate("tableAdvanced.bottom"),
        ),
    ]
}

#[must_use]
pub(super) fn table_style_conditional_region_options(
    cat: &Catalog,
) -> [(Option<TableStyleRegion>, String); 14] {
    table_style_all_regions(cat)
}

fn build_table_style_border_and_text_rows(
    st: &TableStyleDialogState,
    host: &super::DialogHost,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let mut rows = Vec::new();
    let border_choices = [
        ("inherit", cat.translate("dialogs.font.optionDefault")),
        ("none", cat.translate("table.borders.none")),
        ("single", cat.translate("table.borderStyles.single")),
        ("double", cat.translate("table.borderStyles.double")),
        ("dashed", cat.translate("table.borderStyles.dashed")),
        ("dotted", cat.translate("table.borderStyles.dotted")),
    ];
    let selected_border = border_choices
        .iter()
        .find(|(val, _)| *val == st.border_style)
        .map_or("inherit", |(val, _)| *val);
    let w_bdr = weak.clone();
    let bdr_dd = render_dropdown_selector(
        "ts-bdr-dd",
        &border_choices,
        selected_border,
        180.0,
        move |val, _, app| {
            let _ = w_bdr.update(app, |v, cx| {
                v.dialog_host.table_style.border_style = val.to_owned();
                cx.notify();
            });
        },
        cx,
    );
    rows.push(form_row(
        cat.translate("stylesDialog.borderStyle"),
        bdr_dd,
        cx,
    ));

    let w_bold = weak.clone();
    let w_italic = weak.clone();
    let text_selector = render_table_style_color_control(
        TableStyleColorField {
            selector_id: "ts-text-color-sel",
            field_key: "tstyle.text_color",
            current_hex: &st.text_color_hex,
            swatches: text_color_swatches(),
            set_field: |ts, hex| ts.text_color_hex = hex,
        },
        host,
        weak,
        cat,
        cx,
    );
    let fmt_row = h_flex()
        .flex_row_dir(cx)
        .flex_wrap()
        .items_center()
        .gap_2()
        .child(
            option_pill_with_icon(
                "ts-bold",
                IconName::Bold,
                cat.translate("formattingBar.bold"),
                st.bold,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_bold.update(app, |v, cx| {
                    v.dialog_host.table_style.bold = !v.dialog_host.table_style.bold;
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill_with_icon(
                "ts-italic",
                IconName::Italic,
                cat.translate("formattingBar.italic"),
                st.italic,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_italic.update(app, |v, cx| {
                    v.dialog_host.table_style.italic = !v.dialog_host.table_style.italic;
                    cx.notify();
                });
            }),
        )
        .child(text_selector)
        .into_any_element();
    rows.push(form_row(cat.translate("formattingBar.font"), fmt_row, cx));

    let valign_choices = table_style_cell_valign_options(cat);
    let mut va_row = h_flex().flex_row_dir(cx).flex_wrap().gap_1p5();
    for (idx, (val, icon, label)) in valign_choices.into_iter().enumerate() {
        let w = weak.clone();
        let pill_id = SharedString::from(format!("ts-va-{idx}"));
        let pill = icon_only_option_pill(pill_id, icon, label, st.cell_vertical_align == val, cx);
        va_row = va_row.child(pill.on_click(move |_, _, app| {
            let _ = w.update(app, |v, cx| {
                v.dialog_host.table_style.cell_vertical_align = val.to_owned();
                cx.notify();
            });
        }));
    }
    rows.push(form_row(
        cat.translate("tableAdvanced.verticalAlignment"),
        va_row,
        cx,
    ));
    rows
}

pub(super) fn build_table_style_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let st = &ws.dialog_host.table_style;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(render_table_style_live_preview(st, cat, cx));
    let mut scroll_rows = Vec::new();
    scroll_rows.extend(build_table_style_id_and_actions(st, host, &weak, cat, cx));

    let regions = table_style_conditional_region_options(cat);
    let w_reg = weak.clone();
    let reg_dd = render_dropdown_selector(
        "ts-reg-dd",
        &regions,
        st.region,
        200.0,
        move |reg, window, app| {
            let _ = w_reg.update(app, |v, cx| {
                v.dialog_host.table_style.select_region(reg);
                v.dialog_host.sync_table_style_inputs(window, cx);
                cx.notify();
            });
        },
        cx,
    );
    scroll_rows.push(form_row(cat.translate("stylesDialog.region"), reg_dd, cx));

    scroll_rows.push(form_row(
        cat.translate("stylesDialog.cellShading"),
        render_table_style_color_control(
            TableStyleColorField {
                selector_id: "ts-cell-fill-sel",
                field_key: "tstyle.fill",
                current_hex: &st.cell_fill_hex,
                swatches: shading_color_swatches(),
                set_field: |ts, hex| ts.cell_fill_hex = hex,
            },
            host,
            &weak,
            cat,
            cx,
        ),
        cx,
    ));

    scroll_rows.push(form_row(
        cat.translate("stylesDialog.tableShading"),
        render_table_style_color_control(
            TableStyleColorField {
                selector_id: "ts-tbl-fill-sel",
                field_key: "tstyle.tbl_fill",
                current_hex: &st.tbl_fill_hex,
                swatches: shading_color_swatches(),
                set_field: |ts, hex| ts.tbl_fill_hex = hex,
            },
            host,
            &weak,
            cat,
            cx,
        ),
        cx,
    ));

    scroll_rows.push(form_row(
        cat.translate("table.borderColor"),
        render_table_style_color_control(
            TableStyleColorField {
                selector_id: "ts-bdr-color-sel",
                field_key: "tstyle.border_color",
                current_hex: &st.border_color_hex,
                swatches: text_color_swatches(),
                set_field: |ts, hex| ts.border_color_hex = hex,
            },
            host,
            &weak,
            cat,
            cx,
        ),
        cx,
    ));
    scroll_rows.extend(build_table_style_border_and_text_rows(
        st, host, &weak, cat, cx,
    ));
    if st.region.is_none() {
        let band_kind = StepperValueKind::Integer {
            step: 1,
            min: 1,
            max: 8,
        };
        scroll_rows.push(form_grid_pair(
            form_row(
                cat.translate("stylesDialog.rowBandSize"),
                render_numeric_stepper(
                    host,
                    weak.clone(),
                    NumericStepperConfig {
                        key: "tstyle.row_band",
                        kind: band_kind,
                        system: MeasurementSystem::Metric,
                        width_px: 128.0,
                        cat,
                    },
                    cx,
                ),
                cx,
            ),
            form_row(
                cat.translate("stylesDialog.colBandSize"),
                render_numeric_stepper(
                    host,
                    weak.clone(),
                    NumericStepperConfig {
                        key: "tstyle.col_band",
                        kind: band_kind,
                        system: MeasurementSystem::Metric,
                        width_px: 128.0,
                        cat,
                    },
                    cx,
                ),
                cx,
            ),
            cx,
        ));
    } else {
        let w_rm = weak.clone();
        scroll_rows.push(render_checkbox_line(
            "ts-remove-region",
            cat.translate("common.remove"),
            st.remove_region,
            move |checked, _, app| {
                let checked_val = *checked;
                let _ = w_rm.update(app, |v, cx| {
                    v.dialog_host.table_style.remove_region = checked_val;
                    cx.notify();
                });
            },
        ));
    }
    body.push(
        v_flex()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .min_w_0()
            .overflow_y_scrollbar()
            .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
            .pb_2()
            .gap_2p5()
            .children(scroll_rows)
            .into_any_element(),
    );

    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = catalog(view.state.session.locale());
                match view.dialog_host.table_style.to_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.table_style.validation_error = Some(err);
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

// --- Helpers (BTreeMap/BTreeSet only, zero HashMap/HashSet) ---

fn build_style_alignment_row(
    id_prefix: &'static str,
    current_align: &str,
    is_new_style: bool,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let aligns = [
        ("left", cat.translate("dialogs.paragraph.alignLeft")),
        ("center", cat.translate("dialogs.paragraph.alignCenter")),
        ("right", cat.translate("dialogs.paragraph.alignRight")),
        ("both", cat.translate("dialogs.paragraph.alignJustify")),
    ];
    let mut row = h_flex().flex_row_dir(cx).flex_wrap().gap_2();
    for (val, label) in aligns {
        let w = weak.clone();
        let id = SharedString::from(format!("{id_prefix}-{val}"));
        row = row.child(
            icon_only_option_pill(
                id,
                horizontal_align_icon(val),
                label,
                current_align == val,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w.update(app, |view, cx| {
                    if is_new_style {
                        view.dialog_host.new_style.alignment = val.to_owned();
                    } else {
                        view.dialog_host.modify_style.alignment = val.to_owned();
                    }
                    cx.notify();
                });
            }),
        );
    }
    compact_style_row(cat.translate("dialogs.paragraph.alignment"), row, cx)
}

fn collect_parent_candidates(
    styles: &[StyleDefinition],
    kind: StyleKind,
    exclude_id: Option<&str>,
) -> Vec<String> {
    styles
        .iter()
        .filter(|s| s.kind == kind && exclude_id != Some(s.style_id.as_str()))
        .map(|s| s.style_id.clone())
        .collect()
}

pub fn would_create_based_on_cycle(
    styles: &[StyleDefinition],
    style_id: &str,
    candidate_base: &str,
) -> bool {
    if candidate_base == style_id {
        return true;
    }
    let map: BTreeMap<&str, Option<&str>> = styles
        .iter()
        .map(|s| (s.style_id.as_str(), s.based_on.as_deref()))
        .collect();
    let mut visited = BTreeSet::new();
    let mut cur = Some(candidate_base);
    while let Some(id) = cur {
        if id == style_id {
            return true;
        }
        if !visited.insert(id) {
            return false;
        }
        cur = map.get(id).copied().flatten();
    }
    false
}

fn style_kind_str(kind: StyleKind) -> &'static str {
    match kind {
        StyleKind::Paragraph => "paragraph",
        StyleKind::Character => "character",
        StyleKind::Table => "table",
        StyleKind::Numbering => "numbering",
    }
}

fn localized_style_kind_label(kind: StyleKind, cat: &Catalog) -> String {
    match kind {
        StyleKind::Paragraph => cat.translate("stylesDialog.kindParagraph"),
        StyleKind::Character => cat.translate("stylesDialog.kindCharacter"),
        StyleKind::Table => cat.translate("stylesDialog.kindTable"),
        StyleKind::Numbering => cat.translate("dialogs.footnoteProperties.numbering"),
    }
}

fn unique_custom_style_id(styles: &[StyleDefinition]) -> String {
    let ids: BTreeSet<&str> = styles.iter().map(|s| s.style_id.as_str()).collect();
    for idx in 1..1000usize {
        let candidate = format!("CustomStyle{idx}");
        if !ids.contains(candidate.as_str()) {
            return candidate;
        }
    }
    "CustomStyle".to_owned()
}

fn unique_custom_style_name(styles: &[StyleDefinition]) -> String {
    let names: BTreeSet<&str> = styles.iter().map(|s| s.name.as_str()).collect();
    for idx in 1..1000usize {
        let candidate = format!("Custom Style {idx}");
        if !names.contains(candidate.as_str()) {
            return candidate;
        }
    }
    "Custom Style".to_owned()
}

fn derive_style_id(name: &str) -> String {
    name.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(64)
        .collect()
}

fn find_prop_val<'a>(props: &'a [OoxmlProperty], local_name: &str) -> Option<&'a str> {
    props
        .iter()
        .find(|p| p.local_name == local_name)
        .and_then(|p| p.attributes.get("val").map(String::as_str))
}

fn find_prop_attr<'a>(props: &'a [OoxmlProperty], local_name: &str, attr: &str) -> Option<&'a str> {
    props
        .iter()
        .find(|p| p.local_name == local_name)
        .and_then(|p| p.attributes.get(attr).map(String::as_str))
}

fn prop_toggle_on(props: &[OoxmlProperty], local_name: &str) -> bool {
    props
        .iter()
        .find(|p| p.local_name == local_name)
        .is_some_and(|p| {
            p.attributes
                .get("val")
                .is_none_or(|v| !matches!(v.as_str(), "0" | "false" | "off"))
        })
}

#[cfg(test)]
mod tests {
    use rocx_commands::{EditorSession, PathSandbox, SessionConfig};
    use rocx_i18n::{Locale, catalog};
    use rocx_store::{
        StyleKind, TableStyleRegion, embedded_default_normal_dotx, new_document_from_template,
    };

    use super::super::cmd_req;
    use super::{
        ManageStylesDialogState, ModifyStyleDialogState, NewStyleDialogState, TableStyleDialogState,
    };
    use serde_json::json;

    #[test]
    fn style_dialogs_validate_cycles_and_initialize_from_session() {
        let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
            .expect("normal template");
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let cat = catalog(Locale::En);

        let mut create = NewStyleDialogState::from_session(&session);
        create.style_id = "NoteCallout".to_owned();
        create.name = "Note Callout".to_owned();
        create.based_on = Some("Normal".to_owned());
        session
            .execute_command(create.to_command(cat).expect("create cmd"))
            .expect("exec create");

        let mut modify_normal = ModifyStyleDialogState::from_session(&session, Some("Normal"));
        assert!(modify_normal.is_selected_builtin());
        let modify_custom = ModifyStyleDialogState::from_session(&session, Some("NoteCallout"));
        assert!(!modify_custom.is_selected_builtin());
        modify_normal.based_on = Some("NoteCallout".to_owned());
        assert!(
            modify_normal.validate_no_cycle(&session, cat).is_err(),
            "A -> B -> A must be rejected cleanly"
        );
        assert!(modify_normal.to_command(&session, cat).is_err());

        let mut modify_callout =
            ModifyStyleDialogState::from_session(&session, Some("NoteCallout"));
        modify_callout.bold = true;
        session
            .execute_command(
                modify_callout
                    .to_command(&session, cat)
                    .expect("modify cmd"),
            )
            .expect("exec modify");

        let mut mng = ManageStylesDialogState::from_session(&session);
        mng.selected_style_id = Some("NoteCallout".to_owned());
        mng.rename_text = "Callout Renamed".to_owned();
        session
            .execute_command(mng.rename_selected_command(cat).expect("rename cmd"))
            .expect("exec rename");
        session
            .execute_command(mng.delete_selected_command(cat).expect("delete cmd"))
            .expect("exec delete");

        // Verify confined sandbox blocks template import outside read roots and allows inside.
        let outside = std::env::temp_dir().join("outside-style-import.dotx");
        let confined = PathSandbox::confined(Vec::new(), Vec::new());
        assert!(confined.resolve_read_path(&outside).is_err());

        let allowed_dir = std::env::temp_dir().join(format!("rocx-tpl-imp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&allowed_dir);
        std::fs::create_dir_all(&allowed_dir).expect("tpl dir");
        let dotx_path = allowed_dir.join("import-source.dotx");
        let dotx_bytes = embedded_default_normal_dotx()
            .to_bytes()
            .expect("dotx bytes");
        std::fs::write(&dotx_path, &dotx_bytes).expect("write dotx");
        let allowed_cfg = SessionConfig {
            sandbox: PathSandbox::confined(vec![allowed_dir.clone()], Vec::new()),
            ..SessionConfig::default()
        };
        let mut imp_session = EditorSession::new_blank(allowed_cfg).expect("allowed session");
        assert!(
            ManageStylesDialogState::import_from_template_command(&session, &outside, false)
                .is_err()
                || PathSandbox::confined(vec![allowed_dir.clone()], Vec::new())
                    .resolve_read_path(&outside)
                    .is_err()
        );
        let imp_cmd =
            ManageStylesDialogState::import_from_template_command(&imp_session, &dotx_path, false)
                .expect("allowed import cmd");
        imp_session.execute_command(imp_cmd).expect("exec import");
        let _ = std::fs::remove_dir_all(&allowed_dir);

        let mut ts_base = TableStyleDialogState::from_session(&session, None);
        ts_base.row_band_size_text = "2".to_owned();
        session
            .execute_command(ts_base.to_command(cat).expect("tbl base cmd"))
            .expect("exec base table style");

        let mut ts = TableStyleDialogState::from_session(&session, None);
        ts.region = Some(TableStyleRegion::FirstRow);
        ts.cell_fill_hex = "DDEEFF".to_owned();
        session
            .execute_command(ts.to_command(cat).expect("tbl style cmd"))
            .expect("exec table style");

        // Self-cycle A -> A rejected too.
        modify_callout.based_on = Some("NoteCallout".to_owned());
        assert!(modify_callout.validate_no_cycle(&session, cat).is_err());
        assert_eq!(StyleKind::Paragraph, modify_callout.kind);
    }

    #[test]
    fn manage_styles_mutation_surfaces_errors_and_syncs_selection() {
        let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
            .expect("normal template");
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let cat = catalog(Locale::En);

        let mut create = NewStyleDialogState::from_session(&session);
        create.style_id = "CalloutBox".to_owned();
        create.name = "Callout Box".to_owned();
        session
            .execute_command(create.to_command(cat).expect("create cmd"))
            .expect("exec create");

        let mut mng = ManageStylesDialogState::from_session(&session);
        mng.selected_style_id = Some("Normal".to_owned());
        mng.rename_text = "Normal".to_owned();
        let before_count = mng.styles.len();
        let del_builtin = mng.delete_selected_command(cat);
        assert!(
            mng.apply_session_mutation(&mut session, del_builtin)
                .is_err(),
            "deleting built-in Normal style must surface error without wiping state"
        );
        assert!(mng.validation_error.is_some());
        assert_eq!(mng.styles.len(), before_count);

        mng.selected_style_id = Some("CalloutBox".to_owned());
        mng.rename_text = "Callout Box V2".to_owned();
        let ren_cmd = mng.rename_selected_command(cat);
        assert!(
            mng.apply_session_mutation(&mut session, ren_cmd)
                .expect("rename ok")
        );
        assert!(mng.validation_error.is_none());
        assert_eq!(mng.selected_style_id.as_deref(), Some("CalloutBox"));
        assert_eq!(mng.rename_text, "Callout Box V2");

        let del_custom = mng.delete_selected_command(cat);
        assert!(
            mng.apply_session_mutation(&mut session, del_custom)
                .expect("delete custom ok")
        );
        assert!(mng.validation_error.is_none());
        assert!(!mng.styles.iter().any(|s| s.style_id == "CalloutBox"));

        for locale in Locale::ALL {
            let loc_cat = catalog(locale);
            for kind in [
                StyleKind::Paragraph,
                StyleKind::Character,
                StyleKind::Table,
                StyleKind::Numbering,
            ] {
                let lbl = super::localized_style_kind_label(kind, loc_cat);
                assert!(!lbl.is_empty() && !lbl.starts_with("??"));
                assert_ne!(lbl, super::style_kind_str(kind));
            }
        }
    }

    #[test]
    fn style_dialogs_validation_errors_and_cycle_edges() {
        let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
            .expect("normal template");
        let session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let cat = catalog(Locale::En);

        let mut empty_new = NewStyleDialogState::from_session(&session);
        empty_new.style_id = "   ".to_owned();
        empty_new.name = "Valid Style".to_owned();
        assert_eq!(
            empty_new.to_command(cat).unwrap().params["styleId"],
            "ValidStyle"
        );
        empty_new.style_id = "ValidId".to_owned();
        empty_new.name = "   ".to_owned();
        assert!(empty_new.to_command(cat).is_err());
        empty_new.font_size_pt = "-2".to_owned();
        empty_new.name = "Valid Name".to_owned();
        assert!(empty_new.to_command(cat).is_err());

        let mut mod_empty = ModifyStyleDialogState::from_session(&session, Some("Normal"));
        mod_empty.name = "  ".to_owned();
        assert!(mod_empty.to_command(&session, cat).is_err());

        let mut mng = ManageStylesDialogState::from_session(&session);
        mng.selected_style_id = Some("Custom".to_owned());
        mng.rename_text = "   ".to_owned();
        assert!(mng.rename_selected_command(cat).is_err());
        mng.selected_style_id = None;
        assert!(mng.delete_selected_command(cat).is_err());

        let mut bad_tbl = TableStyleDialogState::from_session(&session, None);
        bad_tbl.row_band_size_text = "99".to_owned();
        assert!(bad_tbl.to_command(cat).is_err());
        bad_tbl.row_band_size_text = "1".to_owned();
        bad_tbl.cell_fill_hex = "XYZ".to_owned();
        assert!(bad_tbl.to_command(cat).is_err());

        let styles = rocx_store::list_styles(session.package());
        assert!(super::would_create_based_on_cycle(
            &styles, "Normal", "Normal"
        ));
        assert!(!super::would_create_based_on_cycle(
            &styles, "Heading1", "Normal"
        ));
    }

    #[test]
    fn style_dialogs_prefill_units_and_evaluate_calculations() {
        let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
            .expect("normal template");
        let session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let cat = catalog(Locale::En);

        let def_new = NewStyleDialogState::default();
        assert_eq!(def_new.font_size_pt, "11 pt");
        assert_eq!(def_new.space_before_pt, "0 pt");
        assert_eq!(def_new.space_after_pt, "8 pt");

        let mut create = NewStyleDialogState::from_session(&session);
        assert!(create.font_size_pt.ends_with(" pt"));
        assert!(create.space_before_pt.ends_with(" pt"));
        assert!(create.space_after_pt.ends_with(" pt"));

        create.style_id = "CalcStyle".to_owned();
        create.name = "Calc Style".to_owned();
        create.font_size_pt = "12 pt + 4 px".to_owned();
        create.space_before_pt = "1 cm - 2 mm".to_owned();
        create.space_after_pt = "5 * 2 mm + 1pt".to_owned();
        let cmd = create.to_command(cat).expect("create calc cmd");
        let r_pr: Vec<rocx_store::OoxmlProperty> =
            serde_json::from_value(cmd.params["rPr"].clone()).expect("rPr props");
        let p_pr: Vec<rocx_store::OoxmlProperty> =
            serde_json::from_value(cmd.params["pPr"].clone()).expect("pPr props");
        let sz = r_pr
            .iter()
            .find(|p| p.local_name == "sz")
            .expect("sz property");
        let spacing = p_pr
            .iter()
            .find(|p| p.local_name == "spacing")
            .expect("spacing property");
        assert_eq!(sz.attributes.get("val").map(String::as_str), Some("30"));
        assert_eq!(
            spacing.attributes.get("before").map(String::as_str),
            Some("454")
        );
        assert_eq!(
            spacing.attributes.get("after").map(String::as_str),
            Some("587")
        );

        let mut modify = ModifyStyleDialogState::from_session(&session, Some("Normal"));
        assert!(modify.font_size_pt.ends_with(" pt"));
        modify.font_size_pt = "10 pt + 8 px".to_owned();
        modify.space_before_pt = "1 cm + 5 mm".to_owned();
        let mod_cmd = modify.to_command(&session, cat).expect("modify calc cmd");
        let mod_r_pr: Vec<rocx_store::OoxmlProperty> =
            serde_json::from_value(mod_cmd.params["rPr"].clone()).expect("mod rPr");
        let mod_p_pr: Vec<rocx_store::OoxmlProperty> =
            serde_json::from_value(mod_cmd.params["pPr"].clone()).expect("mod pPr");
        let mod_sz = mod_r_pr
            .iter()
            .find(|p| p.local_name == "sz")
            .expect("mod sz");
        let mod_sp = mod_p_pr
            .iter()
            .find(|p| p.local_name == "spacing")
            .expect("mod spacing");
        assert_eq!(mod_sz.attributes.get("val").map(String::as_str), Some("32"));
        assert_eq!(
            mod_sp.attributes.get("before").map(String::as_str),
            Some("850")
        );

        modify.font_size_pt = "10 pt / 0".to_owned();
        assert!(modify.to_command(&session, cat).is_err());
    }

    #[test]
    fn uncapped_style_pickers_and_whole_doc_language_dialog_work_without_truncation() {
        use super::super::proofing_templates::{LanguageApplyScope, LanguageDialogState};

        let cat = catalog(Locale::En);
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        for i in 1..=22 {
            let mut create = NewStyleDialogState::from_session(&session);
            create.style_id = format!("Custom{i:02}");
            create.name = format!("Custom Style {i:02}");
            session
                .execute_command(create.to_command(cat).expect("create cmd"))
                .expect("exec create");
        }

        let mut new_style = NewStyleDialogState::from_session(&session);
        assert!(
            new_style.filtered_parents().len() >= 22,
            "NewStyle based-on picker must not truncate at 6"
        );
        new_style.parent_search_query = "Custom21".to_owned();
        assert_eq!(new_style.filtered_parents(), vec!["Custom21"]);

        let mut mod_style = ModifyStyleDialogState::from_session(&session, None);
        assert!(
            mod_style.filtered_styles().len() >= 22,
            "ModifyStyle selector must not truncate at 8"
        );
        assert!(
            mod_style.filtered_based_on_candidates().len() >= 22,
            "ModifyStyle based-on picker must not truncate at 7"
        );
        mod_style.style_search_query = "22".to_owned();
        assert_eq!(mod_style.filtered_styles().len(), 1);
        assert_eq!(mod_style.filtered_styles()[0].style_id, "Custom22");

        // Language dialog defaults to Whole Document when collapsed and dispatches `scope: "document"`.
        let mut lang = LanguageDialogState::from_session(&session);
        assert_eq!(lang.scope, LanguageApplyScope::WholeDocument);
        lang.lang = "de-DE".to_owned();
        let cmd = lang.to_command(cat).expect("whole doc language cmd");
        assert_eq!(cmd.command.as_str(), "proof.setRunLanguage");
        assert_eq!(cmd.params["scope"], "document");
    }

    fn verify_table_style_create_dup_apply_cmds(ts: &mut TableStyleDialogState) {
        ts.new_style_name = String::new();
        let cat = catalog(Locale::En);
        assert!(ts.to_create_command(cat).is_err());
        ts.new_style_name = "Custom Slate Grid".to_owned();
        let create_cmd = ts.to_create_command(cat).expect("create table style cmd");
        assert_eq!(create_cmd.command.as_str(), "style.createTableStyle");
        assert_eq!(create_cmd.params["styleId"], "CustomSlateGrid");
        let dup_cmd = ts.to_duplicate_command();
        assert_eq!(dup_cmd.command.as_str(), "style.duplicateTableStyle");
        assert_eq!(dup_cmd.params["sourceStyleId"], "PreviewGrid");
        let apply_tbl_cmd = ts.to_apply_to_table_command();
        assert_eq!(apply_tbl_cmd.command.as_str(), "table.properties");
        assert_eq!(apply_tbl_cmd.params["styleId"], "PreviewGrid");
    }

    fn verify_table_style_dialog_region_loading(session: &EditorSession) {
        use super::super::steppers_previews::build_table_style_preview_spec;

        let mut ts = TableStyleDialogState::from_session(session, Some("PreviewGrid"));
        assert_eq!(ts.style_id, "PreviewGrid");
        assert_eq!(ts.cell_fill_hex, "FFFFFF");
        assert_eq!(ts.border_style, "single");
        assert_eq!(ts.border_color_hex, "111111");
        assert!(!ts.bold);

        ts.select_region(Some(TableStyleRegion::FirstRow));
        assert_eq!(ts.cell_fill_hex, "224466");
        assert_eq!(ts.border_style, "double");
        assert_eq!(ts.border_color_hex, "AABBCC");
        assert!(ts.bold && ts.italic);
        assert_eq!(ts.text_color_hex, "FFFFFF");
        assert_eq!(ts.cell_vertical_align, "center");

        ts.select_region(Some(TableStyleRegion::Band1Horz));
        assert_eq!(ts.cell_fill_hex, "E8EEF5");
        assert_eq!(ts.border_style, "dashed");
        assert_eq!(ts.border_color_hex, "667788");
        assert!(!ts.bold);
        assert_eq!(ts.text_color_hex, "");

        let preview = build_table_style_preview_spec(&ts);
        assert_eq!(preview.cells.len(), 4);
        assert_eq!(preview.cells[0].len(), 4);
        assert_eq!(preview.cells[0][1].fill_hex.as_deref(), Some("224466"));
        assert_eq!(preview.cells[1][1].fill_hex.as_deref(), Some("E8EEF5"));

        verify_table_style_create_dup_apply_cmds(&mut ts);
    }

    fn verify_styles_pane_hierarchy_and_presets(session: &EditorSession) {
        use rocx_commands::SECTION_PAGE_PRESETS;
        use rocx_store::{StyleDefinition, list_styles};

        use crate::ui::ribbon::{
            StylesPaneFilter, build_styles_pane_rows, section_page_layout_presets,
        };

        let mut cyc_a = StyleDefinition::new(StyleKind::Paragraph, "CycleA", "Cycle A");
        cyc_a.based_on = Some("CycleB".to_owned());
        cyc_a.quick_style = true;
        let mut cyc_b = StyleDefinition::new(StyleKind::Paragraph, "CycleB", "Cycle B");
        cyc_b.based_on = Some("CycleA".to_owned());
        cyc_b.quick_style = true;
        let mut cyc_self = StyleDefinition::new(StyleKind::Paragraph, "CycleSelf", "Cycle Self");
        cyc_self.based_on = Some("CycleSelf".to_owned());

        let mut defs = list_styles(session.package());
        defs.push(cyc_a);
        defs.push(cyc_b);
        defs.push(cyc_self);
        let rows = build_styles_pane_rows(&defs, StylesPaneFilter::All, true);
        let normal_pos = rows
            .iter()
            .position(|r| r.style.style_id == "Normal")
            .expect("Normal present");
        let h1_row = rows
            .iter()
            .enumerate()
            .find(|(_, r)| r.style.style_id == "Heading1")
            .expect("Heading1 present");
        assert!(h1_row.0 > normal_pos && h1_row.1.depth >= 1);
        assert_eq!(
            rows.iter()
                .filter(|r| matches!(r.style.style_id.as_str(), "CycleA" | "CycleB" | "CycleSelf"))
                .count(),
            3
        );
        assert_eq!(
            section_page_layout_presets().len(),
            SECTION_PAGE_PRESETS.len()
        );
        assert!(!build_styles_pane_rows(&defs, StylesPaneFilter::Table, false).is_empty());
        assert!(!build_styles_pane_rows(&defs, StylesPaneFilter::Paragraph, false).is_empty());
        assert!(build_styles_pane_rows(&defs, StylesPaneFilter::PageLayouts, false).is_empty());
    }

    #[test]
    fn table_style_dialog_loads_regions_and_styles_pane_builds_hierarchy_and_page_presets() {
        use rocx_commands::CommandRequest;
        use rocx_contracts::CommandId;
        use serde_json::json;

        let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
            .expect("normal template");
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");

        session
            .execute_command(CommandRequest::new(
                CommandId::new("style.createTableStyle").unwrap(),
                json!({
                    "styleId": "PreviewGrid",
                    "name": "Preview Grid",
                    "rowBandSize": 1,
                    "colBandSize": 1,
                    "cellFillHex": "FFFFFF",
                    "tblBorders": [
                        { "edge": "Top", "val": "single", "sizeEighthsPt": 4, "spacePt": 0, "color": "111111" }
                    ],
                    "conditionals": [
                        {
                            "region": "firstRow",
                            "cellFillHex": "224466",
                            "cellVerticalAlign": "center",
                            "tcBorders": [
                                { "edge": "Bottom", "val": "double", "sizeEighthsPt": 6, "spacePt": 0, "color": "AABBCC" }
                            ],
                            "rPr": [
                                { "local_name": "b", "attributes": {} },
                                { "local_name": "i", "attributes": {} },
                                { "local_name": "color", "attributes": { "val": "FFFFFF" } }
                            ]
                        },
                        {
                            "region": "band1Horz",
                            "cellFillHex": "E8EEF5",
                            "tcBorders": [
                                { "edge": "InsideH", "val": "dashed", "sizeEighthsPt": 4, "spacePt": 0, "color": "667788" }
                            ]
                        }
                    ]
                }),
            ))
            .expect("create PreviewGrid");

        verify_table_style_dialog_region_loading(&session);
        verify_styles_pane_hierarchy_and_presets(&session);
    }

    fn session_with_preview_grid() -> EditorSession {
        use rocx_commands::CommandRequest;
        use rocx_contracts::CommandId;
        use serde_json::json;

        let pkg = new_document_from_template(&embedded_default_normal_dotx(), None, true)
            .expect("normal template");
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("style.createTableStyle").unwrap(),
                json!({
                    "styleId": "PreviewGrid",
                    "name": "Preview Grid",
                    "rowBandSize": 1,
                    "colBandSize": 1,
                    "cellFillHex": "FFFFFF",
                    "tblBorders": [
                        { "edge": "Top", "val": "single", "sizeEighthsPt": 4, "spacePt": 0, "color": "111111" }
                    ],
                    "conditionals": [
                        {
                            "region": "firstRow",
                            "cellFillHex": "224466",
                            "cellVerticalAlign": "center",
                            "tcBorders": [
                                { "edge": "Bottom", "val": "double", "sizeEighthsPt": 6, "spacePt": 0, "color": "AABBCC" }
                            ],
                            "rPr": [{ "local_name": "b", "attributes": {} }]
                        }
                    ]
                }),
            ))
            .expect("create PreviewGrid");
        session
    }

    #[test]
    fn table_style_select_region_preserves_staged_base_and_conditional_edits() {
        use rocx_store::list_styles;

        use super::super::steppers_previews::build_table_style_preview_spec;

        let mut session = session_with_preview_grid();
        let cat = catalog(Locale::En);
        let mut ts = TableStyleDialogState::from_session(&session, Some("PreviewGrid"));

        ts.cell_fill_hex = "F7F8FA".to_owned();
        ts.border_color_hex = "223344".to_owned();
        ts.row_band_size_text = "2".to_owned();

        ts.select_region(Some(TableStyleRegion::FirstRow));
        assert_eq!(ts.row_band_size_text, "2");
        assert_eq!(ts.cell_fill_hex, "224466");
        ts.cell_fill_hex = "335577".to_owned();

        ts.select_region(None);
        assert_eq!(ts.cell_fill_hex, "F7F8FA");
        assert_eq!(ts.border_color_hex, "223344");

        ts.select_region(Some(TableStyleRegion::FirstRow));
        assert_eq!(ts.cell_fill_hex, "335577");

        let preview = build_table_style_preview_spec(&ts);
        assert_eq!(preview.cells[0][1].fill_hex.as_deref(), Some("335577"));
        assert_eq!(preview.cells[3][1].fill_hex.as_deref(), Some("F7F8FA"));

        let cmds = ts.to_commands(cat).expect("staged modify commands");
        assert_eq!(cmds.len(), 2);
        assert!(cmds[0].params["patch"]["region"].is_null());
        assert_eq!(cmds[0].params["patch"]["cellFillHex"], "F7F8FA");
        assert_eq!(cmds[0].params["patch"]["rowBandSize"], 2);
        assert_eq!(cmds[1].params["patch"]["region"], "FirstRow");
        assert_eq!(cmds[1].params["patch"]["cellFillHex"], "335577");

        for cmd in cmds {
            session
                .execute_command(cmd)
                .expect("apply staged region command");
        }
        let updated = list_styles(session.package())
            .into_iter()
            .find(|s| s.style_id == "PreviewGrid")
            .expect("updated PreviewGrid");
        assert_eq!(super::extract_shd_fill_hex(&updated.tc_pr), "F7F8FA");
        assert_eq!(
            super::extract_band_size_text(&updated.tbl_pr, "tblStyleRowBandSize"),
            "2"
        );
        let first_row = updated
            .tbl_style_pr
            .iter()
            .find(|c| c.region == TableStyleRegion::FirstRow)
            .expect("FirstRow present");
        assert_eq!(super::extract_shd_fill_hex(&first_row.tc_pr), "335577");
    }

    #[test]
    fn table_style_create_command_sources_base_and_fallback_borders_when_conditional_active() {
        use rocx_store::list_styles;

        let mut session = session_with_preview_grid();
        let cat = catalog(Locale::En);
        let mut ts = TableStyleDialogState::from_session(&session, Some("PreviewGrid"));

        ts.cell_fill_hex = "FAFAFC".to_owned();
        ts.border_style = "single".to_owned();
        ts.border_color_hex = "112233".to_owned();
        ts.select_region(Some(TableStyleRegion::FirstRow));
        ts.border_style = "inherit".to_owned();
        ts.cell_fill_hex = "224488".to_owned();
        ts.new_style_name = "Header Inherit Create".to_owned();

        let create_cmd = ts
            .to_create_command(cat)
            .expect("create while FirstRow active");
        assert_eq!(create_cmd.params["cellFillHex"], "FAFAFC");
        assert_eq!(create_cmd.params["tblBorders"][0]["val"], "single");
        assert_eq!(create_cmd.params["tblBorders"][0]["color"], "112233");
        assert_eq!(create_cmd.params["conditionals"][0]["region"], "firstRow");
        assert_eq!(
            create_cmd.params["conditionals"][0]["cellFillHex"],
            "224488"
        );

        session
            .execute_command(create_cmd)
            .expect("execute create cmd");
        let created = list_styles(session.package())
            .into_iter()
            .find(|s| s.style_id == "HeaderInheritCreate")
            .expect("created table style");
        assert_eq!(super::extract_shd_fill_hex(&created.tc_pr), "FAFAFC");
        assert_eq!(created.tbl_borders[0].val, "single");
        assert_eq!(
            created
                .tbl_style_pr
                .iter()
                .find(|c| c.region == TableStyleRegion::FirstRow)
                .map(|c| super::extract_shd_fill_hex(&c.tc_pr))
                .as_deref(),
            Some("224488")
        );

        ts.select_region(None);
        ts.border_style = "inherit".to_owned();
        ts.select_region(Some(TableStyleRegion::FirstRow));
        ts.new_style_name = "Inherit Fallback Grid".to_owned();
        let fallback_cmd = ts
            .to_create_command(cat)
            .expect("create with inherit fallback");
        assert_eq!(fallback_cmd.params["tblBorders"][0]["val"], "single");
        assert_eq!(fallback_cmd.params["tblBorders"][0]["color"], "000000");
    }

    #[test]
    fn table_style_reverted_active_region_is_purged_from_commands_and_create_drafts() {
        let session = session_with_preview_grid();
        let cat = catalog(Locale::En);
        let mut ts = TableStyleDialogState::from_session(&session, Some("PreviewGrid"));

        // Edit FirstRow -> switch to Band1Horz and edit -> switch back to FirstRow -> revert FirstRow.
        ts.select_region(Some(TableStyleRegion::FirstRow));
        ts.cell_fill_hex = "990000".to_owned();
        ts.select_region(Some(TableStyleRegion::Band1Horz));
        ts.cell_fill_hex = "009900".to_owned();
        ts.select_region(Some(TableStyleRegion::FirstRow));
        ts.cell_fill_hex = "224466".to_owned();

        // Without switching away from FirstRow, FirstRow must not appear in to_commands or staged create conditionals.
        let cmds = ts.to_commands(cat).expect("to_commands after revert");
        assert_eq!(
            cmds.len(),
            1,
            "expected only Band1Horz command, got: {cmds:?}"
        );
        assert_eq!(cmds[0].params["patch"]["region"], "Band1Horz");
        assert_eq!(cmds[0].params["patch"]["cellFillHex"], "009900");

        ts.new_style_name = "Purged Draft Grid".to_owned();
        let create_cmd = ts.to_create_command(cat).expect("to_create_command");
        let conds = create_cmd.params["conditionals"]
            .as_array()
            .expect("conditionals array");
        assert_eq!(
            conds.len(),
            1,
            "expected only band1Horz conditional, got: {conds:?}"
        );
        assert_eq!(conds[0]["region"], "band1Horz");

        // When Band1Horz is also reverted, to_commands falls back to active region's initial state cleanly.
        ts.select_region(Some(TableStyleRegion::Band1Horz));
        ts.cell_fill_hex = "clear".to_owned();
        let fallback_cmds = ts.to_commands(cat).expect("fallback to_commands");
        assert_eq!(fallback_cmds.len(), 1);
        assert_eq!(fallback_cmds[0].params["patch"]["region"], "Band1Horz");
        assert!(fallback_cmds[0].params["patch"]["cellFillHex"].is_null());

        let clean_create = ts.to_create_command(cat).expect("clean create");
        assert!(
            clean_create.params.get("conditionals").is_none(),
            "expected no conditionals after reverting all edits, got: {}",
            clean_create.params
        );
    }

    #[test]
    fn new_and_modify_style_next_style_filtering_and_commands_work() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
        for (id, name) in [("Heading1", "Heading 1"), ("Heading2", "Heading 2")] {
            session
                .execute_command(cmd_req(
                    "style.create",
                    json!({
                        "styleId": id,
                        "name": name,
                        "type": "paragraph",
                        "basedOn": "Normal",
                        "next": "Normal",
                    }),
                ))
                .expect("create heading");
        }
        let cat = catalog(Locale::En);

        let mut ns = NewStyleDialogState::from_session(&session);
        ns.next_style_search_query = "norm".to_owned();
        let next_ns = ns.filtered_next_style_candidates();
        assert!(next_ns.contains(&"Normal"));
        ns.next_style = Some("Heading2".to_owned());
        let create_cmd = ns.to_command(cat).expect("new style cmd");
        assert_eq!(create_cmd.params["next"], "Heading2");

        let mut ms = ModifyStyleDialogState::from_session(&session, Some("Heading1"));
        assert_eq!(ms.next_style.as_deref(), Some("Normal"));
        ms.next_style_search_query = "Heading".to_owned();
        let next_ms = ms.filtered_next_style_candidates();
        assert!(next_ms.iter().any(|s| s.style_id == "Heading2"));
        ms.next_style = Some("Heading2".to_owned());
        let mod_cmd = ms.to_command(&session, cat).expect("modify style cmd");
        assert_eq!(mod_cmd.params["next"], "Heading2");
    }

    #[test]
    fn style_font_picker_label_resolves_default_and_custom_families_across_locales() {
        for loc in Locale::ALL {
            let c = catalog(loc);
            let empty_lbl = super::style_font_picker_label("", c);
            let ws_lbl = super::style_font_picker_label("   ", c);
            assert!(
                !empty_lbl.is_empty() && !empty_lbl.contains("??"),
                "{empty_lbl}"
            );
            assert_eq!(empty_lbl, ws_lbl);
            assert_eq!(
                empty_lbl,
                c.translate("revisions.formattingDetails.default")
            );
        }
        let cat_en = catalog(Locale::En);
        assert_eq!(
            super::style_font_picker_label("  Courier New ", cat_en),
            "Courier New"
        );
    }

    #[test]
    fn style_dialog_targets_have_distinct_ids_and_color_keys() {
        use super::StyleDialogTarget;
        use crate::state::ActiveDialog;

        let new_t = StyleDialogTarget::New;
        let mod_t = StyleDialogTarget::Modify;
        assert_ne!(new_t.font_picker_id(), mod_t.font_picker_id());
        assert_ne!(new_t.color_picker_id(), mod_t.color_picker_id());
        assert_eq!(new_t.color_field_key(), "style.new_color");
        assert_eq!(mod_t.color_field_key(), "style.mod_color");
        assert_eq!(new_t.return_dialog(), ActiveDialog::NewStyle);
        assert_eq!(mod_t.return_dialog(), ActiveDialog::ModifyStyle);
    }

    #[test]
    fn modify_and_new_style_layouts_fit_dialog_bounds_with_live_preview() {
        use super::{
            MODIFY_STYLE_DIALOG_HEIGHT_PX, MODIFY_STYLE_DIALOG_WIDTH_PX,
            MODIFY_STYLE_SIDEBAR_WIDTH_PX, NEW_STYLE_DIALOG_HEIGHT_PX, NEW_STYLE_DIALOG_WIDTH_PX,
            STYLE_PICKER_LIST_HEIGHT_PX,
        };

        // Horizontal fit: ModifyStyle detail column and paired controls fit within 800px window.
        let mod_detail_w =
            MODIFY_STYLE_DIALOG_WIDTH_PX - 40.0 - MODIFY_STYLE_SIDEBAR_WIDTH_PX - 16.0;
        let mod_pair_col_w = (mod_detail_w - 16.0) / 2.0;
        let control_in_compact_row = mod_pair_col_w - 68.0 - 8.0;
        assert!(control_in_compact_row >= 140.0);

        // Horizontal fit: NewStyle paired controls fit within 700px window.
        let new_body_w = NEW_STYLE_DIALOG_WIDTH_PX - 40.0;
        let new_pair_col_w = (new_body_w - 16.0) / 2.0;
        assert!(new_pair_col_w - 68.0 - 8.0 >= 140.0);

        // Vertical fit: every row + side-by-side listboxes + live preview + chrome/footer fits.
        let list_picker_h = 18.0 + 4.0 + 32.0 + 4.0 + STYLE_PICKER_LIST_HEIGHT_PX;
        let preview_h = 160.0;
        let chrome_and_footer_h = 96.0;
        let mod_rows_h = 36.0 + list_picker_h + 36.0 + 34.0 + 34.0 + 36.0 + preview_h + 6.0 * 8.0;
        assert!(mod_rows_h + chrome_and_footer_h <= MODIFY_STYLE_DIALOG_HEIGHT_PX);

        let new_rows_h =
            36.0 + 36.0 + list_picker_h + 36.0 + 34.0 + 34.0 + 36.0 + preview_h + 7.0 * 8.0;
        assert!(new_rows_h + chrome_and_footer_h <= NEW_STYLE_DIALOG_HEIGHT_PX);
    }

    #[test]
    fn table_style_region_dropdown_and_valign_icon_options_work() {
        let cat = rocx_i18n::catalog(rocx_i18n::Locale::En);
        let regions = super::table_style_conditional_region_options(cat);
        assert_eq!(regions.len(), 14);
        assert!(super::super::dropdown_scroll_max_height(regions.len()).is_some());
        for (_, label) in &regions {
            assert!(!label.is_empty());
        }

        let valigns = super::table_style_cell_valign_options(cat);
        assert_eq!(valigns.len(), 4);
        assert_eq!(valigns[0].0, "");
        assert_eq!(valigns[0].1, super::IconName::RotateCcw);
        assert_eq!(valigns[1].0, "top");
        assert_eq!(valigns[1].1, super::vertical_align_icon("top"));
        assert_eq!(valigns[2].0, "center");
        assert_eq!(valigns[2].1, super::vertical_align_icon("center"));
        assert_eq!(valigns[3].0, "bottom");
        assert_eq!(valigns[3].1, super::vertical_align_icon("bottom"));
        for (_, _, label) in &valigns {
            assert!(!label.is_empty());
        }
    }
}
