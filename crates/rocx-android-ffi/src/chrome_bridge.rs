//! Android Ribbon / Classic Menus & Toolbars / QAT projections, slot dispatch, localization,
//! 8 side-pane JSON snapshots, and TalkBack virtual accessibility tree projection.

use std::collections::{BTreeMap, BTreeSet};

use rocx_commands::{
    CLASSIC_MENUS, CLASSIC_TOOLBARS, ChromeMode, ClassicMenuItem, CommandRequest, CustomKeymap,
    DEFAULT_QAT_SLOTS, EditorSession, EffectiveShortcutEntry, KeyPlatform, RIBBON_TABS,
    SlotDispatchKind, SlotShape, context_is_active, execute_slot, format_chord,
    list_effective_shortcuts, sanitize_qat_slots, shortcut_action_id, slot_descriptor, slot_state,
};
use rocx_contracts::{CommandId, MarkupViewMode, NodeId, RevisionKind};
use rocx_i18n::{Catalog, Locale, TextDirection, catalog};
use rocx_layout::{
    BlockBox, CropRectFraction, DocumentLayout, InlineSpacerKind, PageLayout, ParagraphBox,
    PositionedRun, PositionedRunKind, TableBox,
};
use rocx_review::{CommentService, RevisionInventory};
use rocx_store::ops::find_element_in_part;
use rocx_store::{
    MAX_STYLE_CHAIN_DEPTH, NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, StoryScope,
    StyleDefinition, StyleKind, XmlNamespace, list_styles, read_drawing_decorative,
};
use serde_json::{Value, json};

use crate::error::AndroidFfiError;

const MAX_CLASSIC_SUBMENU_DEPTH: usize = 8;
const MAX_A11Y_WALK_DEPTH: usize = 256;
const ASVG_NS: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";

/// Live toolbar/ribbon/menu control descriptor and evaluated state for Android chrome rendering.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidChromeSlot {
    /// Stable slot identifier (for example `"text.bold"`).
    pub id: String,
    /// Localized accessible label for the control.
    pub label: String,
    /// `true` when the control can currently be invoked.
    pub enabled: bool,
    /// `true` when the control represents an active toggle/choice state.
    pub checked: bool,
    /// Visual widget shape (`"icon"`, `"stepper"`, `"dropdown"`, or `"color_split"`).
    pub shape: String,
    /// Dispatch mechanism (`"command"`, `"value"`, `"save"`, `"load"`, `"export"`, `"dialog"`, `"mode_toggle"`).
    pub dispatch_kind: String,
    /// Optional formatted keyboard shortcut label (for example `"Ctrl+B"`).
    pub shortcut: Option<String>,
}

/// One labeled group inside a Modern Ribbon tab.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidRibbonGroup {
    /// Stable group identifier.
    pub id: String,
    /// Localized group caption.
    pub label: String,
    /// Ordered slots rendered inside this group.
    pub slots: Vec<AndroidChromeSlot>,
}

/// One tab inside the Modern Ribbon projection.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidRibbonTab {
    /// Stable tab identifier.
    pub id: String,
    /// Localized tab header label.
    pub label: String,
    /// `true` when this tab is contextual (Table, Picture, HeaderFooter, Equation, Shape).
    pub contextual: bool,
    /// `true` when this tab should currently be visible for the active selection/story.
    pub visible: bool,
    /// Ordered ribbon groups in this tab.
    pub groups: Vec<AndroidRibbonGroup>,
}

/// One item or separator inside a Classic Word dropdown menu.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidClassicMenuEntry {
    /// `true` when this entry is a visual divider rule (`slot` is `None`).
    pub is_separator: bool,
    /// Projected slot entry when `is_separator` is `false`.
    pub slot: Option<AndroidChromeSlot>,
}

/// One top-level Classic Word menu bar dropdown.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidClassicMenu {
    /// Stable menu identifier.
    pub id: String,
    /// Localized menu label.
    pub label: String,
    /// Ordered dropdown entries and separators.
    pub items: Vec<AndroidClassicMenuEntry>,
}

/// One Classic Word compact icon toolbar (`Standard`, `Formatting`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidClassicToolbar {
    /// Stable toolbar identifier.
    pub id: String,
    /// Localized toolbar name.
    pub label: String,
    /// Ordered toolbar slots.
    pub slots: Vec<AndroidChromeSlot>,
}

pub(crate) fn ribbon_projection(session: &EditorSession) -> Vec<AndroidRibbonTab> {
    let cat = catalog(session.locale());
    let shortcuts = list_effective_shortcuts(KeyPlatform::Windows, &CustomKeymap::default());
    RIBBON_TABS
        .iter()
        .map(|tab| {
            let visible = tab.context.is_none_or(|ctx| context_is_active(session, ctx));
            let groups = tab
                .groups
                .iter()
                .map(|grp| AndroidRibbonGroup {
                    id: grp.id.to_owned(),
                    label: cat.translate(grp.label_key),
                    slots: grp
                        .slots
                        .iter()
                        .map(|sid| project_slot(session, cat, &shortcuts, sid))
                        .collect(),
                })
                .collect();
            AndroidRibbonTab {
                id: tab.id.to_owned(),
                label: cat.translate(tab.label_key),
                contextual: tab.context.is_some(),
                visible,
                groups,
            }
        })
        .collect()
}

pub(crate) fn classic_menus_projection(session: &EditorSession) -> Vec<AndroidClassicMenu> {
    let cat = catalog(session.locale());
    let shortcuts = list_effective_shortcuts(KeyPlatform::Windows, &CustomKeymap::default());
    CLASSIC_MENUS
        .iter()
        .map(|menu| {
            let mut items = Vec::new();
            flatten_menu_items(session, cat, &shortcuts, menu.items, 0, &mut items);
            AndroidClassicMenu {
                id: menu.id.to_owned(),
                label: cat.translate(menu.label_key),
                items,
            }
        })
        .collect()
}

pub(crate) fn classic_toolbars_projection(session: &EditorSession) -> Vec<AndroidClassicToolbar> {
    let cat = catalog(session.locale());
    let shortcuts = list_effective_shortcuts(KeyPlatform::Windows, &CustomKeymap::default());
    CLASSIC_TOOLBARS
        .iter()
        .map(|tb| AndroidClassicToolbar {
            id: tb.id.to_owned(),
            label: cat.translate(tb.label_key),
            slots: tb
                .slots
                .iter()
                .map(|sid| project_slot(session, cat, &shortcuts, sid))
                .collect(),
        })
        .collect()
}

pub(crate) fn qat_slots_projection(
    session: &EditorSession,
    custom_slot_ids: &[String],
) -> Vec<AndroidChromeSlot> {
    let cat = catalog(session.locale());
    let shortcuts = list_effective_shortcuts(KeyPlatform::Windows, &CustomKeymap::default());
    let ids: Vec<String> = if custom_slot_ids.is_empty() {
        DEFAULT_QAT_SLOTS.iter().map(|s| (*s).to_owned()).collect()
    } else {
        sanitize_qat_slots(custom_slot_ids)
    };
    ids.into_iter()
        .map(|sid| project_slot(session, cat, &shortcuts, &sid))
        .collect()
}

pub(crate) fn execute_slot_action(
    session: &mut EditorSession,
    slot_id: &str,
    params_json: Option<&str>,
) -> Result<(String, bool), AndroidFfiError> {
    let trimmed = slot_id.trim();
    let Some(desc) = slot_descriptor(trimmed) else {
        return Err(AndroidFfiError::invalid_input(format!(
            "unknown chrome slot `{trimmed}`"
        )));
    };
    let parsed_params: Option<Value> = match params_json {
        Some(raw) if !raw.trim().is_empty() => Some(serde_json::from_str(raw)?),
        _ => None,
    };

    if trimmed == "view.chrome_mode" {
        let next = match parsed_params.as_ref().and_then(Value::as_str) {
            Some("classic") => ChromeMode::ClassicMenus,
            Some("ribbon") => ChromeMode::ModernRibbon,
            _ => match session.chrome_mode() {
                ChromeMode::ModernRibbon => ChromeMode::ClassicMenus,
                ChromeMode::ClassicMenus => ChromeMode::ModernRibbon,
            },
        };
        session.set_chrome_mode(next);
        let mode_str = match next {
            ChromeMode::ModernRibbon => "ribbon",
            ChromeMode::ClassicMenus => "classic",
        };
        let body = json!({
            "command": trimmed,
            "changed": false,
            "data": { "chromeMode": mode_str },
        });
        return Ok((serde_json::to_string(&body)?, false));
    }

    if desc.command.is_none() {
        let body = json!({
            "command": trimmed,
            "changed": false,
            "data": {
                "hostDispatch": true,
                "dispatchKind": dispatch_kind_str(desc.dispatch),
                "slotId": trimmed,
            },
        });
        return Ok((serde_json::to_string(&body)?, false));
    }

    let outcome = execute_slot(session, trimmed, parsed_params)?;
    let invalidate = outcome.changed || slot_mutates_selection_or_view(trimmed);
    Ok((serde_json::to_string(&outcome)?, invalidate))
}

pub(crate) fn set_locale(session: &mut EditorSession, bcp47_tag: &str) -> bool {
    let locale = Locale::from_bcp47(bcp47_tag);
    session.set_locale(locale);
    session.direction() == TextDirection::Rtl
}

pub(crate) fn translate_key(session: &EditorSession, key: &str) -> String {
    catalog(session.locale()).translate(key)
}

pub(crate) fn side_pane_snapshot_json(
    session: &mut EditorSession,
    pane_id: &str,
) -> Result<String, AndroidFfiError> {
    let payload = match pane_id.trim().to_ascii_lowercase().as_str() {
        "navigation" => build_navigation_pane_json(session)?,
        "styles" => build_styles_pane_json(session)?,
        "style_inspector" => build_style_inspector_pane_json(session),
        "comments" => build_comments_pane_json(session)?,
        "reviewing" => build_reviewing_pane_json(session)?,
        "version_history" => build_version_history_pane_json(session)?,
        "image_settings" => build_image_settings_pane_json(session),
        "table_settings" => build_table_settings_pane_json(session),
        other => {
            return Err(AndroidFfiError::invalid_input(format!(
                "unknown side pane `{other}`"
            )));
        }
    };
    Ok(serde_json::to_string(&payload)?)
}

pub(crate) fn accessibility_tree_json(
    session: &mut EditorSession,
    page_index: u32,
) -> Result<String, AndroidFfiError> {
    let layout = session.ensure_layout()?.clone();
    let idx = page_index as usize;
    let Some(page) = layout.pages.get(idx) else {
        return Err(AndroidFfiError::invalid_input(format!(
            "page index {page_index} out of bounds (page count {})",
            layout.pages.len()
        )));
    };
    let mut collector = A11yJsonCollector::new(session, &layout);
    let nodes = collector.collect_page(page);
    let tree = json!({
        "pageIndex": page_index,
        "pageWidthPt": page.width_pt,
        "pageHeightPt": page.height_pt,
        "nodes": nodes,
    });
    Ok(serde_json::to_string(&tree)?)
}

fn flatten_menu_items(
    session: &EditorSession,
    cat: &Catalog,
    shortcuts: &[EffectiveShortcutEntry],
    items: &[ClassicMenuItem],
    depth: usize,
    out: &mut Vec<AndroidClassicMenuEntry>,
) {
    if depth >= MAX_CLASSIC_SUBMENU_DEPTH {
        return;
    }
    for item in items {
        match item {
            ClassicMenuItem::Slot(sid) => out.push(AndroidClassicMenuEntry {
                is_separator: false,
                slot: Some(project_slot(session, cat, shortcuts, sid)),
            }),
            ClassicMenuItem::Separator => out.push(AndroidClassicMenuEntry {
                is_separator: true,
                slot: None,
            }),
            ClassicMenuItem::Submenu { items: child, .. } => {
                flatten_menu_items(session, cat, shortcuts, child, depth + 1, out);
            }
        }
    }
}

fn project_slot(
    session: &EditorSession,
    cat: &Catalog,
    shortcuts: &[EffectiveShortcutEntry],
    slot_id: &str,
) -> AndroidChromeSlot {
    let desc = slot_descriptor(slot_id);
    let state = slot_state(session, slot_id);
    let label = desc.map_or_else(|| slot_id.to_owned(), |d| cat.translate(d.label_key));
    let shape = desc.map_or("icon", |d| shape_str(d.shape)).to_owned();
    let dispatch_kind = desc
        .map_or("command", |d| dispatch_kind_str(d.dispatch))
        .to_owned();
    let shortcut = shortcut_label_for_slot(slot_id, desc.and_then(|d| d.command), shortcuts);
    AndroidChromeSlot {
        id: slot_id.to_owned(),
        label,
        enabled: state.enabled,
        checked: state.active,
        shape,
        dispatch_kind,
        shortcut,
    }
}

const fn shape_str(shape: SlotShape) -> &'static str {
    match shape {
        SlotShape::Icon => "icon",
        SlotShape::Stepper => "stepper",
        SlotShape::Dropdown => "dropdown",
        SlotShape::ColorSplit => "color_split",
    }
}

const fn dispatch_kind_str(kind: SlotDispatchKind) -> &'static str {
    match kind {
        SlotDispatchKind::Command => "command",
        SlotDispatchKind::Value => "value",
        SlotDispatchKind::Save => "save",
        SlotDispatchKind::Load => "load",
        SlotDispatchKind::Export => "export",
        SlotDispatchKind::Dialog => "dialog",
        SlotDispatchKind::ModeToggle => "mode_toggle",
    }
}

fn slot_mutates_selection_or_view(slot_id: &str) -> bool {
    slot_id.starts_with("view.")
        || slot_id.starts_with("edit.")
        || slot_id.starts_with("review.")
}

fn shortcut_label_for_slot(
    slot_id: &str,
    command: Option<&str>,
    entries: &[EffectiveShortcutEntry],
) -> Option<String> {
    let find_action = |action_id: &str| {
        entries
            .iter()
            .find(|e| e.action_id == action_id)
            .and_then(|e| e.effective_chord)
            .map(|c| format_chord(KeyPlatform::Windows, c))
    };
    if let Some(mapped) = mapped_shortcut_action(slot_id)
        && let Some(lbl) = find_action(&mapped)
    {
        return Some(lbl);
    }
    if let Some(lbl) = find_action(slot_id) {
        return Some(lbl);
    }
    command.and_then(find_action)
}

fn mapped_shortcut_action(slot_id: &str) -> Option<String> {
    let pair = match slot_id {
        "file.new" => ("file.newBlank", "{}"),
        "file.open" => ("ui.openFile", "{}"),
        "file.saveAs" => ("ui.openSaveAs", "{}"),
        "file.print" => ("ui.openPrint", "{}"),
        "edit.find" => ("ui.openFind", "{}"),
        "edit.replace" => ("ui.openReplace", "{}"),
        "edit.goTo" => ("ui.openGoTo", "{}"),
        "app.settings" => ("ui.openSettings", "{}"),
        "insert.hyperlink" => ("ui.openHyperlink", "{}"),
        "insert.bookmark" => ("ui.openBookmark", "{}"),
        "edit.paste" => ("edit.paste", r#"{"mode":"keepSourceFormatting"}"#),
        "edit.pastePlain" => ("edit.paste", r#"{"mode":"keepTextOnly"}"#),
        "comment.new" => ("comment.create", r#"{"text":""}"#),
        "paragraph.listBullet" => ("paragraph.listToggle", r#"{"kind":"bullet"}"#),
        "paragraph.alignLeft" => ("paragraph.align", r#"{"align":"left"}"#),
        "paragraph.alignCenter" => ("paragraph.align", r#"{"align":"center"}"#),
        "paragraph.alignRight" => ("paragraph.align", r#"{"align":"right"}"#),
        "paragraph.alignJustify" => ("paragraph.align", r#"{"align":"both"}"#),
        "paragraph.increaseIndent" => ("paragraph.indent", r#"{"deltaTwips":720}"#),
        "paragraph.decreaseIndent" => ("paragraph.indent", r#"{"deltaTwips":-720}"#),
        "view.fullScreen" => ("view.toggleFullScreen", "{}"),
        "view.ribbonCollapsed" => ("view.toggleRibbonCollapsed", "{}"),
        "tools.spelling" => ("proof.checkDocument", "{}"),
        "tools.thesaurus" => ("proof.thesaurusLookup", "{}"),
        "edit.formatPainter" => ("edit.formatPainterToggle", "{}"),
        "review.track_changes" => ("review.toggleTrackChanges", "{}"),
        "insert.pageBreak" => ("edit.insertPageBreak", "{}"),
        "insert.equation" | "equation.edit" => ("insert.equation", "{}"),
        _ => return None,
    };
    Some(shortcut_action_id(pair.0, pair.1))
}

fn build_navigation_pane_json(session: &mut EditorSession) -> Result<Value, AndroidFfiError> {
    let layout = session.ensure_layout()?;
    let headings: Vec<Value> = layout
        .toc_entries
        .iter()
        .filter(|e| e.tc_identifier.is_none() && (1..=9).contains(&e.level))
        .map(|e| {
            json!({
                "title": e.title,
                "level": e.level,
                "pageIndex": e.page_index,
                "pageNumber": e.page_number,
                "targetParagraphId": e.target_paragraph_id.0,
            })
        })
        .collect();
    Ok(json!({
        "paneId": "navigation",
        "totalPages": layout.pages.len().max(1),
        "headings": headings,
    }))
}

fn build_styles_pane_json(session: &mut EditorSession) -> Result<Value, AndroidFfiError> {
    let styles = list_styles(session.package());
    let (active_p_style, active_c_style) = active_style_ids(session);
    let cmd = CommandId::new("style.list").map_err(|e| AndroidFfiError::internal(e.to_string()))?;
    let outcome = session.execute_command(CommandRequest::new(cmd, json!({})))?;
    Ok(json!({
        "paneId": "styles",
        "activeParagraphStyleId": active_p_style.unwrap_or_else(|| "Normal".to_owned()),
        "activeCharacterStyleId": active_c_style,
        "styles": outcome.data.get("styles").cloned().unwrap_or_else(|| json!(styles)),
    }))
}

fn build_style_inspector_pane_json(session: &EditorSession) -> Value {
    let styles = list_styles(session.package());
    let styles_by_id: BTreeMap<String, StyleDefinition> =
        styles.into_iter().map(|s| (s.style_id.clone(), s)).collect();
    let (active_p_style, active_c_style) = active_style_ids(session);
    let p_style_id = active_p_style.unwrap_or_else(|| "Normal".to_owned());
    let chain = resolve_style_chain(&styles_by_id, &p_style_id);
    let p_style_name = chain.first().map(|s| display_style_name(s));
    let inheritance_chain: Vec<String> = chain.iter().rev().map(|s| display_style_name(s)).collect();

    let (p_overrides, r_overrides) = collect_direct_overrides(session);
    let has_direct = !p_overrides.is_empty() || !r_overrides.is_empty();
    json!({
        "paneId": "style_inspector",
        "paragraphStyleId": p_style_id,
        "paragraphStyleName": p_style_name,
        "characterStyleId": active_c_style,
        "inheritanceChain": inheritance_chain,
        "directParagraphOverrides": p_overrides,
        "directRunOverrides": r_overrides,
        "hasDirectFormatting": has_direct,
    })
}

fn build_comments_pane_json(session: &EditorSession) -> Result<Value, AndroidFfiError> {
    let threads = CommentService::list_threads(session.package(), None)
        .map_err(|err| AndroidFfiError::internal(err.to_string()))?;
    let can_add = CommandId::new("comment.create")
        .ok()
        .is_some_and(|cmd| session.can_execute(&cmd).enabled);
    let items: Vec<Value> = threads
        .iter()
        .map(|t| {
            let replies: Vec<Value> = t
                .replies
                .iter()
                .map(|r| {
                    json!({
                        "id": r.id,
                        "author": r.author,
                        "date": r.date,
                        "text": r.text,
                    })
                })
                .collect();
            json!({
                "id": t.root.id,
                "author": t.root.author,
                "date": t.root.date,
                "text": t.root.text,
                "resolved": t.done,
                "anchorPage": t.anchor_page,
                "replies": replies,
            })
        })
        .collect();
    Ok(json!({
        "paneId": "comments",
        "activeCommentId": session.active_comment_id(),
        "showComments": session.markup_filter().show_comments,
        "canAddComment": can_add,
        "threads": items,
    }))
}

fn build_reviewing_pane_json(session: &EditorSession) -> Result<Value, AndroidFfiError> {
    let inv = RevisionInventory::scan(session.package())
        .map_err(|err| AndroidFfiError::internal(err.to_string()))?;
    let filter = session.markup_filter();
    let groups: Vec<Value> = inv
        .groups
        .iter()
        .filter(|g| g.is_visible(filter))
        .map(|g| {
            let summary = g
                .atoms
                .first()
                .map(|a| a.summary_text.as_ref())
                .unwrap_or_default();
            json!({
                "groupId": g.group_id.0,
                "kind": revision_kind_str(g.primary_kind),
                "author": g.author,
                "date": g.date,
                "locked": g.locked,
                "atomCount": g.atoms.len(),
                "summary": summary,
            })
        })
        .collect();
    Ok(json!({
        "paneId": "reviewing",
        "trackChanges": session.snapshot().track_revisions,
        "markupMode": markup_mode_str(session.markup_mode()),
        "showInsertionsAndDeletions": filter.show_insertions_deletions,
        "showFormatting": filter.show_formatting,
        "showComments": filter.show_comments,
        "groups": groups,
    }))
}

fn build_version_history_pane_json(session: &mut EditorSession) -> Result<Value, AndroidFfiError> {
    let cat = catalog(session.locale());
    if session.version_store().is_none() {
        return Ok(json!({
            "paneId": "version_history",
            "hasVersionStore": false,
            "canSaveNamed": false,
            "canRestoreIntoCurrent": false,
            "disabledReasonKey": "disabledReason.noVersionHistory",
            "disabledReason": cat.translate("disabledReason.noVersionHistory"),
            "versions": [],
        }));
    }
    let can_save_named = CommandId::new("version.saveNamed")
        .ok()
        .is_some_and(|id| session.can_execute(&id).enabled);
    let can_restore = CommandId::new("version.restoreIntoCurrent")
        .ok()
        .is_some_and(|id| session.can_execute(&id).enabled);
    let cmd = CommandId::new("version.list").map_err(|e| AndroidFfiError::internal(e.to_string()))?;
    let outcome = session.execute_command(CommandRequest::new(cmd, json!({})))?;
    Ok(json!({
        "paneId": "version_history",
        "hasVersionStore": true,
        "canSaveNamed": can_save_named,
        "canRestoreIntoCurrent": can_restore,
        "docKey": outcome.data.get("docKey").cloned().unwrap_or(Value::Null),
        "versions": outcome.data.get("versions").cloned().unwrap_or_else(|| json!([])),
    }))
}

fn build_image_settings_pane_json(session: &EditorSession) -> Value {
    let Some(drawing_id) = session.selection().selected_drawing() else {
        return json!({ "paneId": "image_settings", "hasSelection": false });
    };
    let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
        return json!({ "paneId": "image_settings", "hasSelection": false });
    };
    let Some(drawing) = find_element_in_part(part, drawing_id) else {
        return json!({ "paneId": "image_settings", "hasSelection": false });
    };

    let attrs = collect_drawing_attrs(drawing);
    let wrap_style = if !attrs.is_anchor {
        "inline"
    } else {
        attrs.wrap_style.unwrap_or("square")
    };
    json!({
        "paneId": "image_settings",
        "hasSelection": true,
        "drawingId": drawing_id.0,
        "widthEmu": attrs.width_emu.unwrap_or(0),
        "heightEmu": attrs.height_emu.unwrap_or(0),
        "wrapStyle": wrap_style,
        "rotation60k": attrs.rotation_60k,
        "flipH": attrs.flip_h,
        "flipV": attrs.flip_v,
        "opacityPct": attrs.opacity_pct.unwrap_or(100),
        "crop": {
            "left": attrs.crop.left,
            "top": attrs.crop.top,
            "right": attrs.crop.right,
            "bottom": attrs.crop.bottom,
        },
        "altText": attrs.alt_text.unwrap_or_default(),
        "decorative": read_drawing_decorative(drawing),
    })
}

fn build_table_settings_pane_json(session: &EditorSession) -> Value {
    let Some(part) = story_part_ref(session.package(), session.selection().story()) else {
        return json!({ "paneId": "table_settings", "hasSelection": false });
    };
    let para_id = session.ordered_selection().start.paragraph_id;
    let Some((tbl, row_opt, cell_opt)) = find_enclosing_table_for_para(&part.root, para_id) else {
        return json!({ "paneId": "table_settings", "hasSelection": false });
    };
    let tbl_pr = find_wml_child(tbl, "tblPr");
    let style_id = tbl_pr
        .and_then(|p| find_wml_child(p, "tblStyle"))
        .and_then(|e| e.wml_attr("val"));
    let auto_fit = tbl_pr
        .and_then(|p| find_wml_child(p, "tblLayout"))
        .is_none_or(|e| e.wml_attr("type").unwrap_or("autofit") != "fixed");
    let grid_widths = collect_grid_widths(tbl);
    let col_index = resolve_col_index(row_opt, cell_opt.map(|c| c.id));
    let tr_pr = row_opt.and_then(|r| find_wml_child(r, "trPr"));
    let repeat_header = tr_pr.is_some_and(|p| find_wml_child(p, "tblHeader").is_some());
    let row_height_twips = tr_pr
        .and_then(|p| find_wml_child(p, "trHeight"))
        .and_then(|e| e.wml_attr("val").and_then(|s| s.parse::<i32>().ok()));

    let tc_pr = cell_opt.and_then(|c| find_wml_child(c, "tcPr"));
    let cell_v_align = tc_pr
        .and_then(|p| find_wml_child(p, "vAlign"))
        .and_then(|e| e.wml_attr("val"))
        .unwrap_or("top");
    let cell_fill = tc_pr
        .and_then(|p| find_wml_child(p, "shd"))
        .and_then(|e| e.wml_attr("fill"))
        .unwrap_or("clear");
    let table_styles: Vec<Value> = list_styles(session.package())
        .into_iter()
        .filter(|s| s.kind == StyleKind::Table)
        .map(|s| json!({ "styleId": s.style_id, "name": display_style_name(&s) }))
        .collect();

    json!({
        "paneId": "table_settings",
        "hasSelection": true,
        "tableId": tbl.id.0,
        "rowId": row_opt.map(|r| r.id.0),
        "cellId": cell_opt.map(|c| c.id.0),
        "colIndex": col_index,
        "colCount": grid_widths.len().max(1),
        "styleId": style_id,
        "autoFit": auto_fit,
        "rowHeightTwips": row_height_twips,
        "colWidthTwips": grid_widths.get(col_index).copied(),
        "repeatHeaderRow": repeat_header,
        "cellVAlign": cell_v_align,
        "cellFillHex": cell_fill,
        "tableStyles": table_styles,
    })
}

fn story_part_ref<'a>(
    pkg: &'a OoxmlPackage,
    story: &StoryScope,
) -> Option<&'a rocx_store::OoxmlPart> {
    match story {
        StoryScope::Body => Some(pkg.main_part()),
        StoryScope::HeaderFooter { rel_id } => {
            let rel = pkg
                .relationships()
                .find_by_id(Some(pkg.main_part_id()), rel_id)?;
            let target = rel.resolved_target.as_ref()?;
            pkg.part(target)
        }
        StoryScope::NotesPart { note_kind } => {
            let name = match note_kind {
                rocx_store::NoteKind::Footnote => "word/footnotes.xml",
                rocx_store::NoteKind::Endnote => "word/endnotes.xml",
            };
            let pid = rocx_contracts::PartId::new(name).ok()?;
            pkg.part(&pid)
        }
        StoryScope::Comments => {
            let pid = rocx_contracts::PartId::new("word/comments.xml").ok()?;
            pkg.part(&pid)
        }
    }
}

fn find_wml_child<'a>(elem: &'a OoxmlElement, name: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(name))
        .map(std::convert::AsRef::as_ref)
}

fn active_style_ids(session: &EditorSession) -> (Option<String>, Option<String>) {
    let focus = session.selection().focus();
    let Some(part) = session.package().part(&focus.part_id) else {
        return (None, None);
    };
    let Some(para) = find_element_in_part(part, focus.paragraph_id) else {
        return (None, None);
    };
    let p_pr = find_wml_child(para, "pPr");
    let p_style = p_pr
        .and_then(|p| find_wml_child(p, "pStyle"))
        .and_then(|e| e.wml_attr("val"))
        .map(ToOwned::to_owned);
    let r_style = para
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("r"))
        .and_then(|r| find_wml_child(r, "rPr"))
        .and_then(|rp| find_wml_child(rp, "rStyle"))
        .and_then(|e| e.wml_attr("val"))
        .map(ToOwned::to_owned);
    (p_style, r_style)
}

fn resolve_style_chain<'a>(
    styles: &'a BTreeMap<String, StyleDefinition>,
    style_id: &str,
) -> Vec<&'a StyleDefinition> {
    let mut chain = Vec::new();
    let mut visited = BTreeSet::new();
    let mut cur = Some(style_id);
    while let Some(id) = cur {
        if chain.len() >= MAX_STYLE_CHAIN_DEPTH || !visited.insert(id) {
            break;
        }
        let Some(def) = styles.get(id) else {
            break;
        };
        chain.push(def);
        cur = def.based_on.as_deref();
    }
    chain
}

fn display_style_name(def: &StyleDefinition) -> String {
    if def.name.trim().is_empty() {
        def.style_id.clone()
    } else {
        def.name.clone()
    }
}

fn collect_direct_overrides(session: &EditorSession) -> (Vec<String>, Vec<String>) {
    let focus = session.selection().focus();
    let Some(part) = session.package().part(&focus.part_id) else {
        return (Vec::new(), Vec::new());
    };
    let Some(para) = find_element_in_part(part, focus.paragraph_id) else {
        return (Vec::new(), Vec::new());
    };
    let p_overrides = find_wml_child(para, "pPr")
        .map(|ppr| collect_child_names_excluding(ppr, "pStyle"))
        .unwrap_or_default();
    let r_overrides = if let Some(pending) = session.pending_run_props() {
        pending
            .iter()
            .filter(|p| p.local_name != "rStyle")
            .map(|p| p.local_name.clone())
            .collect()
    } else {
        para.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("r"))
            .and_then(|r| find_wml_child(r, "rPr"))
            .map(|rpr| collect_child_names_excluding(rpr, "rStyle"))
            .unwrap_or_default()
    };
    (p_overrides, r_overrides)
}

fn collect_child_names_excluding(elem: &OoxmlElement, skip: &str) -> Vec<String> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.local_name.as_ref() != skip && e.local_name.as_ref() != "rPr")
        .map(|e| e.local_name.to_string())
        .collect()
}

const fn revision_kind_str(kind: RevisionKind) -> &'static str {
    match kind {
        RevisionKind::Insertion => "insertion",
        RevisionKind::Deletion => "deletion",
        RevisionKind::MoveFrom => "moveFrom",
        RevisionKind::MoveTo => "moveTo",
        RevisionKind::FormatChange => "formatChange",
        RevisionKind::ParagraphMarkInsert => "paragraphMarkInsert",
        RevisionKind::ParagraphMarkDelete => "paragraphMarkDelete",
        RevisionKind::TableRowInsert => "tableRowInsert",
        RevisionKind::TableRowDelete => "tableRowDelete",
        RevisionKind::TableCellMerge => "tableCellMerge",
        RevisionKind::TableCellInsert => "tableCellInsert",
        RevisionKind::TableCellDelete => "tableCellDelete",
        RevisionKind::NumberingChange => "numberingChange",
        RevisionKind::CustomXmlInsert => "customXmlInsert",
        RevisionKind::CustomXmlDelete => "customXmlDelete",
        RevisionKind::CustomXmlMoveFrom => "customXmlMoveFrom",
        RevisionKind::CustomXmlMoveTo => "customXmlMoveTo",
    }
}

const fn markup_mode_str(mode: MarkupViewMode) -> &'static str {
    match mode {
        MarkupViewMode::AllMarkup => "allMarkup",
        MarkupViewMode::SimpleMarkup => "simpleMarkup",
        MarkupViewMode::NoMarkup => "noMarkup",
        MarkupViewMode::Original => "original",
    }
}

#[derive(Default)]
struct DrawingAttrs {
    width_emu: Option<i64>,
    height_emu: Option<i64>,
    is_anchor: bool,
    behind_doc: bool,
    wrap_style: Option<&'static str>,
    rotation_60k: i32,
    flip_h: bool,
    flip_v: bool,
    opacity_pct: Option<i32>,
    crop: CropRectFraction,
    alt_text: Option<String>,
}

fn collect_drawing_attrs(drawing: &OoxmlElement) -> DrawingAttrs {
    let mut out = DrawingAttrs::default();
    let mut stack = vec![drawing];
    while let Some(el) = stack.pop() {
        inspect_drawing_el(el, &mut out);
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    out
}

fn inspect_drawing_el(el: &OoxmlElement, out: &mut DrawingAttrs) {
    match el.local_name.as_ref() {
        "anchor" => {
            out.is_anchor = true;
            out.behind_doc = matches!(
                el.attr(&XmlNamespace::None, "behindDoc"),
                Some("1" | "true")
            );
        }
        "wrapSquare" => out.wrap_style = Some("square"),
        "wrapTight" => out.wrap_style = Some("tight"),
        "wrapThrough" => out.wrap_style = Some("through"),
        "wrapTopAndBottom" => out.wrap_style = Some("topAndBottom"),
        "wrapNone" => {
            out.wrap_style = Some(if out.behind_doc {
                "behindText"
            } else {
                "inFrontOfText"
            });
        }
        "extent" if out.width_emu.is_none() => {
            out.width_emu = el
                .attr(&XmlNamespace::None, "cx")
                .and_then(|s| s.parse::<i64>().ok());
            out.height_emu = el
                .attr(&XmlNamespace::None, "cy")
                .and_then(|s| s.parse::<i64>().ok());
        }
        "xfrm" => {
            out.rotation_60k = el
                .attr(&XmlNamespace::None, "rot")
                .and_then(|s| s.parse::<i32>().ok())
                .unwrap_or(0);
            out.flip_h = matches!(el.attr(&XmlNamespace::None, "flipH"), Some("1" | "true"));
            out.flip_v = matches!(el.attr(&XmlNamespace::None, "flipV"), Some("1" | "true"));
        }
        "alphaModFix" => {
            if let Some(amt) = el
                .attr(&XmlNamespace::None, "amt")
                .and_then(|s| s.parse::<f64>().ok())
            {
                out.opacity_pct = Some((amt / 1000.0).round().clamp(0.0, 100.0) as i32);
            }
        }
        "srcRect" => {
            out.crop = CropRectFraction {
                left: parse_crop(el, "l"),
                top: parse_crop(el, "t"),
                right: parse_crop(el, "r"),
                bottom: parse_crop(el, "b"),
            };
        }
        "docPr" if out.alt_text.is_none() => {
            let _ = ASVG_NS;
            out.alt_text = el.attr(&XmlNamespace::None, "descr").map(ToOwned::to_owned);
        }
        _ => {}
    }
}

fn parse_crop(el: &OoxmlElement, attr: &str) -> f64 {
    el.attr(&XmlNamespace::None, attr)
        .and_then(|s| s.parse::<f64>().ok())
        .map_or(0.0, |v| (v / 100_000.0).clamp(0.0, 0.99))
}

fn find_enclosing_table_for_para(
    root: &OoxmlElement,
    target_para: NodeId,
) -> Option<(&OoxmlElement, Option<&OoxmlElement>, Option<&OoxmlElement>)> {
    fn walk<'a>(
        el: &'a OoxmlElement,
        target: NodeId,
        tbl: Option<&'a OoxmlElement>,
        row: Option<&'a OoxmlElement>,
        cell: Option<&'a OoxmlElement>,
        depth: usize,
    ) -> Option<(&'a OoxmlElement, Option<&'a OoxmlElement>, Option<&'a OoxmlElement>)> {
        if depth > MAX_A11Y_WALK_DEPTH {
            return None;
        }
        let next_tbl = if el.kind == NodeKind::Table || el.is_wml("tbl") {
            Some(el)
        } else {
            tbl
        };
        let next_row = if el.kind == NodeKind::TableRow || el.is_wml("tr") {
            Some(el)
        } else {
            row
        };
        let next_cell = if el.kind == NodeKind::TableCell || el.is_wml("tc") {
            Some(el)
        } else {
            cell
        };
        if el.id == target {
            return next_tbl.map(|t| (t, next_row, next_cell));
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child
                && let Some(found) = walk(ce, target, next_tbl, next_row, next_cell, depth + 1)
            {
                return Some(found);
            }
        }
        None
    }
    walk(root, target_para, None, None, None, 0)
}

fn collect_grid_widths(tbl: &OoxmlElement) -> Vec<i32> {
    find_wml_child(tbl, "tblGrid")
        .map(|grid| {
            grid.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|e| e.is_wml("gridCol"))
                .filter_map(|e| e.wml_attr("w").and_then(|s| s.parse::<i32>().ok()))
                .collect()
        })
        .unwrap_or_default()
}

fn resolve_col_index(row: Option<&OoxmlElement>, cell_id: Option<NodeId>) -> usize {
    let (Some(r), Some(cid)) = (row, cell_id) else {
        return 0;
    };
    r.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableCell || e.is_wml("tc"))
        .position(|c| c.id == cid)
        .unwrap_or(0)
}

struct A11yJsonCollector<'a> {
    session: &'a EditorSession,
    toc_headings: BTreeMap<NodeId, u8>,
    styles_by_id: BTreeMap<String, StyleDefinition>,
    next_id: u64,
}

impl<'a> A11yJsonCollector<'a> {
    fn new(session: &'a EditorSession, layout: &DocumentLayout) -> Self {
        let mut toc_headings = BTreeMap::new();
        for entry in layout.toc_entries.iter() {
            if entry.tc_identifier.is_none() && (1..=9).contains(&entry.level) {
                toc_headings
                    .entry(entry.target_paragraph_id)
                    .or_insert_with(|| entry.level.clamp(1, 6));
            }
        }
        let styles_by_id = list_styles(session.package())
            .into_iter()
            .map(|def| (def.style_id.clone(), def))
            .collect();
        Self {
            session,
            toc_headings,
            styles_by_id,
            next_id: 1,
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }

    fn collect_page(&mut self, page: &PageLayout) -> Vec<Value> {
        let mut out = Vec::new();
        for hf in page.headers.iter() {
            out.extend(self.collect_blocks(&hf.blocks));
        }
        for col in page.columns.iter() {
            out.extend(self.collect_blocks(&col.blocks));
        }
        out.extend(self.collect_blocks(&page.footnotes));
        out.extend(self.collect_blocks(&page.endnotes));
        for hf in page.footers.iter() {
            out.extend(self.collect_blocks(&hf.blocks));
        }
        out
    }

    fn collect_blocks(&mut self, blocks: &[BlockBox]) -> Vec<Value> {
        let mut out = Vec::new();
        for block in blocks {
            match block {
                BlockBox::Paragraph(para) => {
                    if let Some(node) = self.collect_paragraph(para) {
                        out.push(node);
                    }
                }
                BlockBox::Table(table) => out.push(self.collect_table(table)),
                BlockBox::SubDocument(_) => {}
            }
        }
        out
    }

    fn collect_paragraph(&mut self, para: &ParagraphBox) -> Option<Value> {
        let part = self.session.package().part(&para.part_id)?;
        let elem = find_element_in_part(part, para.paragraph_id)?;
        let text = self.session.project_paragraph_text(elem);
        let bounds = rect_json(para.rect);

        if let Some(level) = self.heading_level(para, elem) {
            return Some(json!({
                "id": self.alloc_id(),
                "role": "heading",
                "level": level,
                "paragraphId": para.paragraph_id.0,
                "text": text,
                "boundsPt": bounds,
                "children": [],
            }));
        }

        let mut children = self.collect_links(para, &text);
        children.extend(self.collect_inline_images(part, para));
        let role = if is_list_paragraph(para, elem) {
            "list_item"
        } else {
            "paragraph"
        };
        Some(json!({
            "id": self.alloc_id(),
            "role": role,
            "paragraphId": para.paragraph_id.0,
            "text": text,
            "boundsPt": bounds,
            "children": children,
        }))
    }

    fn collect_table(&mut self, table: &TableBox) -> Value {
        let mut row_nodes = Vec::with_capacity(table.rows.len());
        let mut max_cols = 0usize;
        for (row_idx, row) in table.rows.iter().enumerate() {
            let mut cell_nodes = Vec::with_capacity(row.cells.len());
            for cell in row.cells.iter() {
                let col_span = cell.grid_span.max(1);
                max_cols = max_cols.max(cell.col_index.saturating_add(col_span));
                let children = self.collect_blocks(&cell.blocks);
                cell_nodes.push(json!({
                    "id": self.alloc_id(),
                    "role": "cell",
                    "rowIndex": row_idx,
                    "colIndex": cell.col_index,
                    "rowSpan": cell.row_span.max(1),
                    "colSpan": col_span,
                    "boundsPt": rect_json(cell.rect),
                    "children": children,
                }));
            }
            row_nodes.push(json!({
                "id": self.alloc_id(),
                "role": "row",
                "rowIndex": row_idx,
                "boundsPt": rect_json(row.rect),
                "children": cell_nodes,
            }));
        }
        json!({
            "id": self.alloc_id(),
            "role": "table",
            "rowCount": row_nodes.len(),
            "colCount": max_cols,
            "boundsPt": rect_json(table.rect),
            "children": row_nodes,
        })
    }

    fn collect_links(&mut self, para: &ParagraphBox, utf8_text: &str) -> Vec<Value> {
        let mut out = Vec::new();
        for line in para.lines.iter() {
            for run in line.runs.iter() {
                if run.kind == PositionedRunKind::Hidden || run.width_pt <= 0.0 {
                    continue;
                }
                let Some(url) = run.hyperlink_target.as_deref() else {
                    continue;
                };
                let label = slice_run_text(run, utf8_text);
                let rect = rocx_paint_ir::kurbo::Rect::new(
                    run.x_pt,
                    run.baseline_y_pt - run.ascent_pt,
                    run.x_pt + run.width_pt,
                    run.baseline_y_pt + run.descent_pt,
                );
                out.push(json!({
                    "id": self.alloc_id(),
                    "role": "link",
                    "text": if label.is_empty() { url.to_owned() } else { label },
                    "url": url,
                    "boundsPt": rect_json(rect),
                    "children": [],
                }));
            }
        }
        out
    }

    fn collect_inline_images(
        &mut self,
        part: &rocx_store::OoxmlPart,
        para: &ParagraphBox,
    ) -> Vec<Value> {
        let mut out = Vec::new();
        for line in para.lines.iter() {
            for spacer in line.spacers.iter() {
                if let InlineSpacerKind::InlineDrawing(Some(drawing)) = &spacer.kind
                    && let Some(elem) = find_element_in_part(part, drawing.node_id)
                    && !read_drawing_decorative(elem)
                {
                    let alt = extract_drawing_alt(elem).unwrap_or_default();
                    out.push(json!({
                        "id": self.alloc_id(),
                        "role": "image",
                        "text": alt,
                        "boundsPt": rect_json(drawing.rect),
                        "children": [],
                    }));
                }
            }
        }
        out
    }

    fn heading_level(&self, para: &ParagraphBox, elem: &OoxmlElement) -> Option<u8> {
        if let Some(&lvl) = self.toc_headings.get(&para.paragraph_id) {
            return Some(lvl);
        }
        if let Some(ppr) = find_wml_child(elem, "pPr")
            && let Some(ol) = find_wml_child(ppr, "outlineLvl")
            && let Some(val) = ol.wml_attr("val").and_then(|s| s.trim().parse::<u8>().ok())
            && val < 9
        {
            return Some((val + 1).clamp(1, 6));
        }
        para.style_id
            .as_deref()
            .and_then(|sid| style_heading_level(&self.styles_by_id, sid))
    }
}

fn rect_json(rect: rocx_paint_ir::kurbo::Rect) -> Value {
    json!({
        "leftPt": rect.x0,
        "topPt": rect.y0,
        "widthPt": rect.width(),
        "heightPt": rect.height(),
    })
}

fn style_heading_level(styles: &BTreeMap<String, StyleDefinition>, style_id: &str) -> Option<u8> {
    let chain = resolve_style_chain(styles, style_id);
    for def in chain {
        if let Some(lvl) = heading_level_from_label(&def.style_id)
            .or_else(|| heading_level_from_label(&def.name))
        {
            return Some(lvl);
        }
    }
    heading_level_from_label(style_id)
}

fn heading_level_from_label(label: &str) -> Option<u8> {
    let norm = label.trim().to_ascii_lowercase();
    let suffix = norm.strip_prefix("heading")?.trim();
    let n = suffix.parse::<u8>().ok()?;
    (1..=6).contains(&n).then_some(n)
}

fn is_list_paragraph(para: &ParagraphBox, elem: &OoxmlElement) -> bool {
    if let Some(ppr) = find_wml_child(elem, "pPr")
        && let Some(num_pr) = find_wml_child(ppr, "numPr")
        && find_wml_child(num_pr, "numId")
            .and_then(|e| e.wml_attr("val"))
            .is_some_and(|v| !v.trim().is_empty() && v.trim() != "0")
    {
        return true;
    }
    para.lines
        .iter()
        .any(|line| line.runs.iter().any(|r| r.kind == PositionedRunKind::ListMarker))
}

fn slice_run_text(run: &PositionedRun, utf8_text: &str) -> String {
    let start = run.utf16_start as usize;
    let end = start.saturating_add(run.utf16_len as usize);
    let mut u16_acc = 0usize;
    let mut byte_start = None;
    let mut byte_end = utf8_text.len();
    for (idx, ch) in utf8_text.char_indices() {
        if byte_start.is_none() && u16_acc >= start {
            byte_start = Some(idx);
        }
        if u16_acc >= end {
            byte_end = idx;
            break;
        }
        u16_acc += ch.len_utf16();
    }
    let Some(s) = byte_start else {
        return String::new();
    };
    utf8_text.get(s..byte_end).unwrap_or("").to_owned()
}

fn extract_drawing_alt(root: &OoxmlElement) -> Option<String> {
    let mut stack = vec![root];
    let mut visited = 0usize;
    while let Some(el) = stack.pop() {
        visited += 1;
        if visited > 4_096 {
            return None;
        }
        if matches!(el.local_name.as_ref(), "docPr" | "cNvPr") {
            for attr in ["descr", "title", "name"] {
                if let Some(val) = el
                    .attr(&XmlNamespace::None, attr)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    return Some(val.to_owned());
                }
            }
        }
        for child in el.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce.as_ref());
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
    use rocx_contracts::CommandId;
    use serde_json::{Value, json};

    use super::{
        accessibility_tree_json, classic_menus_projection, classic_toolbars_projection,
        execute_slot_action, qat_slots_projection, ribbon_projection, set_locale,
        side_pane_snapshot_json, translate_key,
    };
    use crate::error::AndroidFfiError;

    fn blank_session() -> EditorSession {
        EditorSession::new_blank(SessionConfig::default()).expect("blank session")
    }

    #[test]
    fn ribbon_classic_qat_projections_and_locale_work() {
        let mut s = blank_session();

        let ribbon = ribbon_projection(&s);
        assert!(ribbon.iter().any(|t| t.id == "home" && t.visible && !t.contextual));
        assert!(ribbon.iter().any(|t| t.id == "table" && t.contextual && !t.visible));

        let menus = classic_menus_projection(&s);
        assert!(menus.iter().any(|m| m.id == "file" && !m.items.is_empty()));

        let toolbars = classic_toolbars_projection(&s);
        assert!(!toolbars.is_empty());

        let default_qat = qat_slots_projection(&s, &[]);
        assert_eq!(default_qat.len(), 5);

        let custom_qat = qat_slots_projection(
            &s,
            &[
                "text.bold".to_owned(),
                "unknown.slot".to_owned(),
                "text.bold".to_owned(),
            ],
        );
        assert_eq!(custom_qat.len(), 1);
        assert_eq!(custom_qat[0].id, "text.bold");

        // Slot dispatch works and toggles chrome mode.
        let (out_json, _) = execute_slot_action(&mut s, "view.chrome_mode", None).expect("chrome");
        assert!(out_json.contains("classic"));
        let (bold_json, _) = execute_slot_action(&mut s, "text.bold", None).expect("bold");
        assert!(bold_json.contains("text.bold"));
        assert!(matches!(
            execute_slot_action(&mut s, "missing.slot", None),
            Err(AndroidFfiError::InvalidInput { .. })
        ));

        // Locale switching returns is_rtl accurately and translates keys.
        assert!(set_locale(&mut s, "ar-EG"));
        let ar_save = translate_key(&s, "toolbar.save");
        assert!(!ar_save.is_empty());
        assert!(!set_locale(&mut s, "en-US"));
        assert_eq!(translate_key(&s, "toolbar.save"), "Save");
    }

    #[test]
    fn all_eight_side_panes_and_a11y_tree_snapshot_work() {
        const TINY_PNG: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];

        let mut s = blank_session();
        s.execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            json!({ "text": "Heading One" }),
        ))
        .expect("insert");
        s.execute_command(CommandRequest::new(
            CommandId::new("paragraph.format").expect("cmd"),
            json!({ "outlineLevel": 0 }),
        ))
        .expect("set outline level");
        s.execute_command(CommandRequest::new(
            CommandId::new("edit.splitParagraph").expect("cmd"),
            json!({}),
        ))
        .expect("split");
        s.execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            json!({ "text": "Body text" }),
        ))
        .expect("body");
        s.execute_command(CommandRequest::new(
            CommandId::new("comment.create").expect("cmd"),
            json!({ "text": "Review comment" }),
        ))
        .expect("comment");

        // Insert image first to verify image_settings when a drawing is selected.
        crate::input_bridge::insert_image_bytes(&mut s, TINY_PNG, "shot.png", Some("Hero"))
            .expect("insert img");
        let img_json: Value =
            serde_json::from_str(&side_pane_snapshot_json(&mut s, "image_settings").expect("img"))
                .expect("json");
        assert_eq!(img_json["hasSelection"], true);
        assert_eq!(img_json["altText"], "Hero");

        // Insert table so caret sits inside table and contextual Table tab + table_settings activate.
        s.execute_command(CommandRequest::new(
            CommandId::new("table.insert").expect("cmd"),
            json!({ "rows": 2, "cols": 2 }),
        ))
        .expect("table");

        let ribbon = ribbon_projection(&s);
        assert!(ribbon.iter().any(|t| t.id == "table" && t.visible));

        for pane in [
            "navigation",
            "styles",
            "style_inspector",
            "comments",
            "reviewing",
            "version_history",
            "image_settings",
            "table_settings",
        ] {
            let raw = side_pane_snapshot_json(&mut s, pane).expect("pane json");
            let val: Value = serde_json::from_str(&raw).expect("valid json");
            assert_eq!(val["paneId"], pane);
        }

        let tbl_json: Value =
            serde_json::from_str(&side_pane_snapshot_json(&mut s, "table_settings").expect("tbl"))
                .expect("json");
        assert_eq!(tbl_json["hasSelection"], true);

        let ver_json: Value =
            serde_json::from_str(&side_pane_snapshot_json(&mut s, "version_history").expect("ver"))
                .expect("json");
        assert_eq!(ver_json["hasVersionStore"], false);

        assert!(matches!(
            side_pane_snapshot_json(&mut s, "nonexistent_pane"),
            Err(AndroidFfiError::InvalidInput { .. })
        ));

        // Accessibility tree for page 0 includes heading, paragraph, and table.
        let a11y_raw = accessibility_tree_json(&mut s, 0).expect("a11y tree");
        let a11y: Value = serde_json::from_str(&a11y_raw).expect("valid json");
        let nodes = a11y["nodes"].as_array().expect("nodes array");
        assert!(nodes.iter().any(|n| n["role"] == "heading"));
        assert!(nodes.iter().any(|n| n["role"] == "table"));

        assert!(matches!(
            accessibility_tree_json(&mut s, 99),
            Err(AndroidFfiError::InvalidInput { .. })
        ));
    }

    #[test]
    fn tracked_changes_styles_image_transforms_and_a11y_list_link_image_work() {
        const TINY_PNG: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];

        let mut s = blank_session();

        // Host-handled dialog slot with command == None returns hostDispatch payload.
        let (host_json, mutated) =
            execute_slot_action(&mut s, "styles.inspector", None).expect("host slot");
        assert!(!mutated);
        assert!(host_json.contains("hostDispatch"));

        // Create custom style inheriting from Normal and apply it + direct bold.
        s.execute_command(CommandRequest::new(
            CommandId::new("style.create").expect("cmd"),
            json!({ "styleId": "CustomNote", "name": "Custom Note", "basedOn": "Normal" }),
        ))
        .expect("create style");
        s.execute_command(CommandRequest::new(
            CommandId::new("style.apply").expect("cmd"),
            json!({ "styleId": "CustomNote" }),
        ))
        .expect("apply style");
        s.execute_command(CommandRequest::new(
            CommandId::new("text.bold").expect("cmd"),
            json!({ "value": true }),
        ))
        .expect("bold");
        s.execute_command(CommandRequest::new(
            CommandId::new("paragraph.align").expect("cmd"),
            json!({ "align": "center" }),
        ))
        .expect("align");
        s.execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            json!({ "text": "Bullet item" }),
        ))
        .expect("insert bullet");

        let insp: Value = serde_json::from_str(
            &side_pane_snapshot_json(&mut s, "style_inspector").expect("inspector"),
        )
        .expect("json");
        assert_eq!(insp["paragraphStyleId"], "CustomNote");
        assert_eq!(insp["hasDirectFormatting"], true);

        s.execute_command(CommandRequest::new(
            CommandId::new("paragraph.listToggle").expect("cmd"),
            json!({ "kind": "bullet" }),
        ))
        .expect("bullet");
        s.execute_command(CommandRequest::new(
            CommandId::new("edit.splitParagraph").expect("cmd"),
            json!({}),
        ))
        .expect("split");
        s.execute_command(CommandRequest::new(
            CommandId::new("insert.hyperlink").expect("cmd"),
            json!({ "url": "https://example.com", "text": "Example" }),
        ))
        .expect("link");

        crate::input_bridge::insert_image_bytes(&mut s, TINY_PNG, "pic.png", Some("Alt"))
            .expect("img");
        let did = s.selection().selected_drawing().expect("drawing id").0;
        s.execute_command(CommandRequest::new(
            CommandId::new("image.wrap").expect("cmd"),
            json!({ "drawingId": did, "mode": "square" }),
        ))
        .expect("wrap");
        s.execute_command(CommandRequest::new(
            CommandId::new("image.crop").expect("cmd"),
            json!({ "drawingId": did, "left": 10_000, "top": 0, "right": 10_000, "bottom": 0 }),
        ))
        .expect("crop");
        let img_pane: Value = serde_json::from_str(
            &side_pane_snapshot_json(&mut s, "image_settings").expect("img pane"),
        )
        .expect("json");
        assert_eq!(img_pane["wrapStyle"], "square");

        let a11y: Value =
            serde_json::from_str(&accessibility_tree_json(&mut s, 0).expect("a11y")).expect("json");
        let nodes = a11y["nodes"].as_array().expect("nodes");
        assert!(nodes.iter().any(|n| n["role"] == "list_item"));
        assert!(nodes.iter().any(|n| {
            n["children"]
                .as_array()
                .is_some_and(|ch| ch.iter().any(|c| c["role"] == "link" || c["role"] == "image"))
        }));

        // Enable track changes and insert tracked text, then verify reviewing pane.
        s.execute_command(CommandRequest::new(
            CommandId::new("review.toggleTrackChanges").expect("cmd"),
            json!({}),
        ))
        .expect("track");
        s.execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").expect("cmd"),
            json!({ "text": " Tracked" }),
        ))
        .expect("tracked text");
        let rev: Value =
            serde_json::from_str(&side_pane_snapshot_json(&mut s, "reviewing").expect("rev"))
                .expect("json");
        assert_eq!(rev["trackChanges"], true);
        assert!(!rev["groups"].as_array().expect("groups").is_empty());
    }
}
