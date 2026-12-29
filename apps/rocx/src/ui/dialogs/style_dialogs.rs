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

fn effective_based_on_redact(styles: &[StyleDefinition], based_on: Option<&str>) -> bool {
    let mut cur = based_on.map(str::to_owned);
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..32 {
        let Some(id) = cur.take() else {
            break;
        };
        if !seen.insert(id.clone()) {
            break;
        }
        let Some(def) = styles.iter().find(|s| s.style_id == id) else {
            break;
        };
        if let Some(r) = def.redact {
            return r;
        }
        cur = def.based_on.clone();
    }
    false
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewStyleDialogState {
    pub style_id: String,
    pub name: String,
    pub kind: StyleKind,
    pub based_on: Option<String>,
    pub next_style: Option<String>,
    pub quick_style: bool,
    pub redact: bool,
    pub parent_redacts: bool,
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
            redact: false,
            parent_redacts: false,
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
        let parent_redacts = effective_based_on_redact(&styles, based_on.as_deref());
        Self {
            style_id: unique_custom_style_id(&styles),
            name: unique_custom_style_name(&styles),
            kind: StyleKind::Paragraph,
            based_on: based_on.clone(),
            next_style: based_on,
            quick_style: true,
            redact: parent_redacts,
            parent_redacts,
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
            if self.kind == StyleKind::Paragraph {
                if self.redact {
                    obj.insert("redact".to_owned(), json!(true));
                } else if self.parent_redacts {
                    obj.insert("redact".to_owned(), json!(false));
                }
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
    pub redact: bool,
    pub parent_redacts: bool,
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
            redact: false,
            parent_redacts: false,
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
        let parent_redacts = if def.kind == StyleKind::Paragraph {
            effective_based_on_redact(&all_styles, def.based_on.as_deref())
        } else {
            false
        };
        let redact = if def.kind == StyleKind::Paragraph {
            def.redact.unwrap_or(parent_redacts)
        } else {
            false
        };
        let mut out = Self {
            style_id: def.style_id.clone(),
            name: def.name.clone(),
            kind: def.kind,
            based_on: def.based_on.clone(),
            next_style: def.next.clone(),
            quick_style: def.quick_style,
            redact,
            parent_redacts,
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
            if self.kind == StyleKind::Paragraph {
                let redact_val = if self.redact {
                    json!(true)
                } else if self.parent_redacts {
                    json!(false)
                } else {
                    serde_json::Value::Null
                };
                obj.insert("redact".to_owned(), redact_val);
            }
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

mod command;

mod style;
#[cfg(test)]
use self::style::style_font_picker_label;
use self::style::{
    active_table_style_at_caret, build_new_style_kind_row, build_style_formatting_section,
    build_style_search_list_picker, compact_style_row, extract_band_size_text,
    extract_border_val_and_color, extract_rpr_style_attrs, extract_shd_fill_hex, extract_tc_valign,
    sanitize_table_style_id, style_list_row, table_region_key,
};

mod manage_styles_dialog;
pub(super) use self::manage_styles_dialog::{
    build_manage_styles_dialog, build_modify_style_dialog, build_new_style_dialog,
    run_manage_styles_action,
};
use self::manage_styles_dialog::{run_table_style_immediate_action, table_style_all_regions};

mod table_style_dialog;
pub(super) use self::table_style_dialog::build_table_style_dialog;
pub use self::table_style_dialog::would_create_based_on_cycle;
use self::table_style_dialog::{
    build_style_alignment_row, collect_parent_candidates, derive_style_id, find_prop_attr,
    find_prop_val, localized_style_kind_label, prop_toggle_on, style_kind_str,
    unique_custom_style_id, unique_custom_style_name,
};
#[cfg(test)]
pub(super) use self::table_style_dialog::{
    table_style_cell_valign_options, table_style_conditional_region_options,
};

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

struct TableStyleColorField<'a> {
    selector_id: &'static str,
    field_key: &'static str,
    current_hex: &'a str,
    swatches: &'static [crate::ui::slot_widgets::ColorSwatch],
    set_field: fn(&mut TableStyleDialogState, String),
}

#[cfg(test)]
mod tests;
