use super::{
    ActiveDialog, ActivePanel, Catalog, ChromeActivationResult, ChromeHostCallbacks, ClassicMenu,
    ClassicMenuItem, ContextKind, DesktopChromeState, DocumentWindowState, EditorSession,
    HostChromeRouter, HostRequestedAction, OoxmlElement, ProjectedClassicMenuItem,
    ProjectedRibbonGroup, ProjectedRibbonTab, ProjectedSlot, RibbonDialogLauncherTarget, RibbonTab,
    SlotState, StoryScope, Value, XmlNamespace, catalog, selection_in_table, slot_descriptor,
};

/// Maps a Modern Ribbon `group_id` to its associated dialog-launcher slot, if one exists.
#[must_use]
pub fn ribbon_group_dialog_launcher(group_id: &str) -> Option<RibbonDialogLauncherTarget> {
    let (slot_id, open_dialog_flag) = match group_id {
        "home.clipboard" => ("edit.pasteSpecial", false),
        "home.font" => ("format.font", false),
        "home.paragraph" | "layout.paragraph" => ("format.paragraph", false),
        "home.editing" => ("edit.find", false),
        "insert.tables" => ("insert.table", true),
        "insert.illustrations" | "shape.insert" => ("insert.shape", false),
        "insert.links" => ("insert.hyperlink", false),
        "insert.symbols" | "equation.symbols" => ("insert.symbol", false),
        "insert.forms" => ("form.properties", false),
        "insert.objects" => ("insert.oleObject", false),
        "design.pageBackground" => ("design.pageBorders", false),
        "layout.pageSetup" | "headerFooter.position" => ("layout.pageSetup", false),
        "references.captions" => ("insert.caption", false),
        "references.citations" => ("bibliography.manageSources", false),
        "references.index" => ("insert.index", false),
        "references.master" | "tools.master" => ("master.manage", false),
        "review.tracking" => ("review.protectDocument", false),
        "review.compare" => ("compare.documents", false),
        "review.history" => ("version.save_named", false),
        "tools.proofing" => ("tools.spelling", false),
        "view.appearance" | "tools.settings" => ("app.settings", false),
        "table.rowsColumns" | "table.style" => ("table.properties", false),
        "table.merge" => ("table.splitCell", false),
        "table.data" => ("table.sort", false),
        "picture.adjust" => ("image.compress", false),
        "picture.size" => ("image.properties", false),
        "equation.tools" => ("equation.edit", false),
        "shape.style" => ("shape.properties", false),
        "shape.textBox" => ("shape.editText", false),
        "shape.size" => ("shape.resize", false),
        _ => return None,
    };
    Some(RibbonDialogLauncherTarget {
        slot_id,
        open_dialog_flag,
    })
}

pub(super) fn session_selection_touches_locked_subdoc(session: &EditorSession) -> bool {
    if !session.is_master_expanded() || !matches!(session.selection().story(), StoryScope::Body) {
        return false;
    }
    let ordered = session.ordered_selection();
    session
        .owning_subdoc_for_node(ordered.start.paragraph_id)
        .is_some_and(|e| e.locked)
        || session
            .owning_subdoc_for_node(ordered.end.paragraph_id)
            .is_some_and(|e| e.locked)
}

/// Formats `err` using master-document locked/unsaved diagnostics when applicable,
/// falling back to [`localized_command_error`].
#[must_use]
pub fn localized_session_command_error(
    session: &EditorSession,
    slot_or_cmd: &str,
    err: &rocx_commands::CommandError,
) -> String {
    if matches!(
        err,
        rocx_commands::CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
    ) && !session.is_viewing_mode()
        && (slot_or_cmd.starts_with("master.") || session_selection_touches_locked_subdoc(session))
    {
        return catalog(session.locale()).translate("dialogs.masterDocument.subdocLockedError");
    }
    if slot_or_cmd.starts_with("master.")
        && err
            .to_string()
            .to_ascii_lowercase()
            .contains("unsaved changes")
    {
        return catalog(session.locale()).translate("dialogs.masterDocument.unsavedSubdocsError");
    }
    localized_command_error(session.locale(), err)
}

/// Formats `err` using its localized `rocx-i18n` disabled-reason key when available.
#[must_use]
pub fn localized_command_error(
    locale: rocx_i18n::Locale,
    err: &rocx_commands::CommandError,
) -> String {
    err.disabled_reason_key()
        .map(|key| rocx_i18n::catalog(locale).translate(key))
        .filter(|msg| !msg.starts_with("??") && !msg.trim().is_empty())
        .unwrap_or_else(|| err.to_string())
}

pub(super) fn host_enabled_state(active: bool) -> SlotState {
    SlotState {
        enabled: true,
        active,
        reason_key: None,
        disabled_reason: String::new(),
    }
}

pub(crate) fn classic_menu_visible(_menu: &ClassicMenu) -> bool {
    true
}

pub(super) fn classic_item_has_visible_slot(
    item: &ClassicMenuItem,
    chrome: &DesktopChromeState,
) -> bool {
    match item {
        ClassicMenuItem::Slot(id) => {
            slot_descriptor(id).is_some() && chrome.feature_visibility.is_slot_visible(id)
        }
        ClassicMenuItem::Separator => false,
        ClassicMenuItem::Submenu { items, .. } => items
            .iter()
            .any(|child| classic_item_has_visible_slot(child, chrome)),
    }
}

pub(crate) fn classic_menu_visible_for_chrome(
    menu: &ClassicMenu,
    chrome: &DesktopChromeState,
) -> bool {
    menu.items
        .iter()
        .any(|item| classic_item_has_visible_slot(item, chrome))
}

pub(crate) fn ribbon_tab_visible(tab: &RibbonTab, session: &EditorSession) -> bool {
    match tab.context {
        None => true,
        Some(ContextKind::Table) => selection_in_table(session),
        Some(ContextKind::Picture) => {
            session.selection().selected_drawing().is_some()
                && !rocx_commands::selected_drawing_is_shape(session)
                && !rocx_commands::selected_drawing_is_smartart(session)
                && !rocx_commands::selected_drawing_is_media_or_ole(session)
        }
        Some(ContextKind::HeaderFooter) => {
            matches!(session.selection().story(), StoryScope::HeaderFooter { .. })
        }
        Some(ContextKind::Equation) => selection_in_equation(session),
        Some(ContextKind::Shape) => rocx_commands::selected_drawing_is_shape(session),
    }
}

pub(crate) fn ribbon_tab_visible_for_chrome(
    tab: &RibbonTab,
    session: &EditorSession,
    chrome: &DesktopChromeState,
) -> bool {
    if !ribbon_tab_visible(tab, session) {
        return false;
    }
    if tab.is_backstage {
        return true;
    }
    tab.groups.iter().any(|grp| {
        grp.slots.iter().any(|id| {
            slot_descriptor(id).is_some() && chrome.feature_visibility.is_slot_visible(id)
        })
    })
}

/// Returns `true` when the active selection sits inside a paragraph containing an OMML equation.
#[must_use]
pub fn selection_in_equation(session: &EditorSession) -> bool {
    let ordered = session.ordered_selection();
    if session
        .find_part_element(&ordered.start.part_id, ordered.start.paragraph_id)
        .is_some_and(elem_contains_omml)
    {
        return true;
    }
    ordered.end.paragraph_id != ordered.start.paragraph_id
        && session
            .find_part_element(&ordered.end.part_id, ordered.end.paragraph_id)
            .is_some_and(elem_contains_omml)
}

pub(super) fn elem_contains_omml(root: &OoxmlElement) -> bool {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if elem.namespace == XmlNamespace::Omml
            && matches!(elem.local_name.as_ref(), "oMath" | "oMathPara")
        {
            return true;
        }
        for child in elem.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    false
}

pub(super) fn project_single_ribbon_tab(
    tab: &RibbonTab,
    session: &EditorSession,
    chrome: &DesktopChromeState,
    cat: &Catalog,
) -> Option<ProjectedRibbonTab> {
    let groups: Vec<ProjectedRibbonGroup> = tab
        .groups
        .iter()
        .filter_map(|grp| {
            let slots: Vec<ProjectedSlot> = grp
                .slots
                .iter()
                .filter(|id| chrome.feature_visibility.is_slot_visible(id))
                .filter_map(|id| project_single_slot(id, session, chrome, cat))
                .collect();
            if slots.is_empty() {
                return None;
            }
            let launcher_target = ribbon_group_dialog_launcher(grp.id)
                .filter(|t| chrome.feature_visibility.is_slot_visible(t.slot_id));
            let dialog_launcher =
                launcher_target.and_then(|t| project_single_slot(t.slot_id, session, chrome, cat));
            Some(ProjectedRibbonGroup {
                id: grp.id,
                label: cat.translate(grp.label_key),
                slots,
                dialog_launcher,
                dialog_launcher_open_flag: launcher_target.is_some_and(|t| t.open_dialog_flag),
            })
        })
        .collect();
    if groups.is_empty() && !tab.is_backstage {
        return None;
    }
    let slots_count = groups.iter().map(|g| g.slots.len()).sum();
    Some(ProjectedRibbonTab {
        id: tab.id,
        label: cat.translate(tab.label_key),
        is_backstage: tab.is_backstage,
        slots_count,
        groups,
    })
}

pub(super) fn collapse_menu_separators(
    items: Vec<ProjectedClassicMenuItem>,
) -> Vec<ProjectedClassicMenuItem> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let is_sep = matches!(item, ProjectedClassicMenuItem::Separator);
        if is_sep
            && (out.is_empty() || matches!(out.last(), Some(ProjectedClassicMenuItem::Separator)))
        {
            continue;
        }
        out.push(item);
    }
    while matches!(out.last(), Some(ProjectedClassicMenuItem::Separator)) {
        out.pop();
    }
    out
}

pub(super) fn project_classic_item(
    item: &ClassicMenuItem,
    session: &EditorSession,
    chrome: &DesktopChromeState,
    cat: &Catalog,
) -> Option<ProjectedClassicMenuItem> {
    match item {
        ClassicMenuItem::Slot(id) => {
            if *id == "help.checkForUpdates" && !chrome.updates_enabled {
                return None;
            }
            if !chrome.feature_visibility.is_slot_visible(id) {
                return None;
            }
            project_single_slot(id, session, chrome, cat).map(ProjectedClassicMenuItem::Slot)
        }
        ClassicMenuItem::Separator => Some(ProjectedClassicMenuItem::Separator),
        ClassicMenuItem::Submenu { label_key, items } => {
            let raw_items: Vec<ProjectedClassicMenuItem> = items
                .iter()
                .filter_map(|child| project_classic_item(child, session, chrome, cat))
                .collect();
            let projected_items = collapse_menu_separators(raw_items);
            if projected_items.is_empty() {
                return None;
            }
            Some(ProjectedClassicMenuItem::Submenu {
                label: cat.translate(label_key),
                items: projected_items,
            })
        }
    }
}

pub(super) fn project_single_slot(
    slot_id: &str,
    session: &EditorSession,
    chrome: &DesktopChromeState,
    cat: &Catalog,
) -> Option<ProjectedSlot> {
    let desc = slot_descriptor(slot_id)?;
    let state = HostChromeRouter::slot_state(session, chrome, desc.id);
    let label = cat.translate(desc.label_key);
    let tooltip = desc.tooltip_key.map(|key| cat.translate(key));
    Some(ProjectedSlot {
        descriptor: desc,
        label,
        tooltip,
        state,
    })
}

pub(super) fn try_host_view_toggle(
    state: &mut DocumentWindowState,
    slot_id: &'static str,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> Option<ChromeActivationResult> {
    let active = match slot_id {
        "view.ruler" => {
            state.chrome.show_ruler = !state.chrome.show_ruler;
            state.chrome.show_ruler
        }
        "view.paragraphMarks" => {
            state.chrome.show_paragraph_marks = !state.chrome.show_paragraph_marks;
            state.chrome.show_paragraph_marks
        }
        "review.redactArea" => {
            state.chrome.redaction_area_draw_mode = !state.chrome.redaction_area_draw_mode;
            if state.chrome.redaction_area_draw_mode {
                state.chrome.image_crop_mode = false;
            }
            state.chrome.redaction_area_draw_mode
        }
        "review.redactPreview" => {
            state.chrome.show_redaction_preview = !state.chrome.show_redaction_preview;
            state.chrome.show_redaction_preview
        }
        "view.navigationPane" => state.toggle_panel_in_dock(ActivePanel::Navigation, None),
        "styles.inspector" => state.toggle_panel_in_dock(ActivePanel::StyleInspector, None),
        "master.showDocument" => {
            state.chrome.outline_view.toggle_master_document_tools();
            state.chrome.outline_view.show_master_document_tools
        }
        _ => return None,
    };
    callbacks.on_view_toggled(slot_id, active);
    Some(ChromeActivationResult::HostViewToggled { slot_id, active })
}

pub(super) fn try_review_panel_or_comment_open(
    state: &mut DocumentWindowState,
    slot_id: &'static str,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> Option<ChromeActivationResult> {
    let active = match slot_id {
        "review.reviewing_pane" => state.toggle_panel_in_dock(ActivePanel::Reviewing, None),
        "comment.show_pane" => state.toggle_panel_in_dock(ActivePanel::Comments, None),
        "version.history" => state.toggle_panel_in_dock(ActivePanel::VersionHistory, None),
        "comment.new" => {
            state.open_panel_preserving_existing_slot(ActivePanel::Comments);
            true
        }
        _ => return None,
    };
    callbacks.on_view_toggled(slot_id, active);
    Some(ChromeActivationResult::HostViewToggled { slot_id, active })
}

pub(super) fn sync_panel_after_slot_exec(state: &mut DocumentWindowState, slot_id: &str) {
    match slot_id {
        "review.reviewing_pane" => {
            if state.session.reviewing_pane_open() {
                state.open_panel_preserving_existing_slot(ActivePanel::Reviewing);
            } else {
                let _ = state.close_panel(ActivePanel::Reviewing);
            }
        }
        "comment.show_pane" => {
            if state.session.comments_pane_open() {
                state.open_panel_preserving_existing_slot(ActivePanel::Comments);
            } else {
                let _ = state.close_panel(ActivePanel::Comments);
            }
        }
        "version.history" => {
            if state.session.version_history_pane_open() {
                state.open_panel_preserving_existing_slot(ActivePanel::VersionHistory);
            } else {
                let _ = state.close_panel(ActivePanel::VersionHistory);
            }
        }
        "review.redact" => {
            if state.session.redaction_pane_open() {
                state.open_panel_preserving_existing_slot(ActivePanel::Redaction);
            } else {
                let _ = state.close_panel(ActivePanel::Redaction);
            }
        }
        _ => {}
    }
}

pub(super) fn sync_status_after_slot_exec(
    state: &mut DocumentWindowState,
    slot_id: &str,
    data: &Value,
) {
    if slot_id != "form.validateAll" {
        return;
    }
    let cat = catalog(state.session.locale());
    let valid = data.get("valid").and_then(Value::as_bool).unwrap_or(false);
    if valid {
        let count = data
            .get("totalControls")
            .and_then(Value::as_u64)
            .unwrap_or(0)
            .to_string();
        let msg = cat
            .format("forms.validatePassed", &[("count", count.as_str())])
            .unwrap_or_else(|_| cat.translate("forms.validatePassed"));
        state
            .chrome
            .set_status_banner(crate::state::StatusBannerKind::Success, msg);
        return;
    }
    let count = data
        .get("errorCount")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .to_string();
    let first = data
        .get("errors")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        .map_or_else(String::new, |err| {
            let alias = err.get("alias").and_then(Value::as_str).unwrap_or("");
            let message = err.get("message").and_then(Value::as_str).unwrap_or("");
            if alias.is_empty() {
                message.to_owned()
            } else if message.is_empty() {
                alias.to_owned()
            } else {
                format!("{alias}: {message}")
            }
        });
    let msg = cat
        .format(
            "forms.validateErrors",
            &[("count", count.as_str()), ("first", first.as_str())],
        )
        .unwrap_or_else(|_| cat.translate("forms.validateErrors"));
    state
        .chrome
        .set_status_banner(crate::state::StatusBannerKind::Error, msg);
}

pub(super) fn try_host_action(
    state: &DocumentWindowState,
    slot_id: &'static str,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> Option<ChromeActivationResult> {
    let action = match slot_id {
        "window.newWindow" => HostRequestedAction::NewWindow,
        "file.startScreen" => HostRequestedAction::StartScreen,
        "file.documentLibrary" => HostRequestedAction::DocumentLibrary,
        "file.exit" => HostRequestedAction::Exit,
        "file.open" => HostRequestedAction::OpenFile,
        "file.newFromTemplate" => HostRequestedAction::NewFromTemplate,
        "file.save" if state.session.requires_save_as() => HostRequestedAction::SaveAs,
        "file.saveAs" => HostRequestedAction::SaveAs,
        "file.exportMarkdown" => HostRequestedAction::ExportMarkdown,
        "file.exportOdt" => HostRequestedAction::ExportOdt,
        "file.exportFodt" => HostRequestedAction::ExportFodt,
        "file.exportHwpx" => HostRequestedAction::ExportHwpx,
        "file.exportRtf" => HostRequestedAction::ExportRtf,
        "file.exportTxt" => HostRequestedAction::ExportTxt,
        "file.exportHtml" => HostRequestedAction::ExportHtml,
        "file.exportEpub" => HostRequestedAction::ExportEpub,
        "file.exportPdf" => HostRequestedAction::ExportPdf,
        "insert.image" => HostRequestedAction::InsertImage,
        "index.applyConcordance" => HostRequestedAction::ApplyConcordance,
        "help.onlineHelp" => HostRequestedAction::OpenOnlineHelp,
        "help.howTo" => HostRequestedAction::OpenHowToHelp,
        "help.checkForUpdates" => HostRequestedAction::CheckForUpdates,
        _ => return None,
    };
    callbacks.on_host_action(slot_id, action);
    Some(ChromeActivationResult::HostActionRequested { slot_id, action })
}

pub(super) fn try_always_dialog(
    state: &mut DocumentWindowState,
    slot_id: &'static str,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> Option<ChromeActivationResult> {
    let dialog = match slot_id {
        "file.print" => ActiveDialog::Print,
        "help.about" => ActiveDialog::About,
        "app.settings" => ActiveDialog::Settings,
        "tools.fontViewer" => ActiveDialog::FontViewer,
        "tools.mailMerge" => ActiveDialog::MailMerge,
        _ => return None,
    };
    state.chrome.active_dialog = dialog;
    callbacks.on_open_dialog(slot_id, dialog);
    Some(ChromeActivationResult::DialogOpened { slot_id, dialog })
}

pub(super) fn is_preload_only_style_dialog_payload(slot_id: &str, value: Option<&Value>) -> bool {
    matches!(
        slot_id,
        "styles.modify" | "table.editTableStyle" | "table.style"
    ) && value.is_some_and(|v| {
        v.as_object()
            .is_some_and(|map| map.len() == 1 && map.get("styleId").is_some_and(Value::is_string))
    })
}

pub(super) fn is_line_numbers_options_payload(slot_id: &str, value: Option<&Value>) -> bool {
    slot_id == "layout.lineNumbers"
        && value.is_some_and(|v| {
            v.as_str() == Some("options")
                || v.get("mode").and_then(Value::as_str) == Some("options")
        })
}

pub(super) fn try_host_dialog(
    state: &mut DocumentWindowState,
    slot_id: &'static str,
    callbacks: &mut dyn ChromeHostCallbacks,
) -> Option<ChromeActivationResult> {
    let dialog = dialog_for_slot(slot_id)?;
    state.chrome.active_dialog = dialog;
    callbacks.on_open_dialog(slot_id, dialog);
    Some(ChromeActivationResult::DialogOpened { slot_id, dialog })
}

/// Returns `true` when invoking `slot_id` from a menu opens a modal dialog or native file picker.
#[must_use]
pub fn slot_opens_dialog_in_menu(slot_id: &str) -> bool {
    if slot_id == "layout.lineNumbers" {
        return false;
    }
    dialog_for_slot(slot_id).is_some()
        || matches!(
            slot_id,
            "file.print"
                | "help.checkForUpdates"
                | "help.about"
                | "app.settings"
                | "tools.fontViewer"
                | "tools.mailMerge"
                | "file.open"
                | "file.newFromTemplate"
                | "file.saveAs"
                | "file.exportMarkdown"
                | "file.exportOdt"
                | "file.exportFodt"
                | "file.exportHwpx"
                | "file.exportRtf"
                | "file.exportTxt"
                | "file.exportHtml"
                | "file.exportEpub"
                | "file.exportPdf"
                | "insert.image"
                | "index.applyConcordance"
                | "master.insertSubDocument"
        )
}

/// Ensures a menu item label that opens a dialog ends with a Unicode ellipsis (`…`).
#[must_use]
pub fn ensure_menu_ellipsis(label: String) -> String {
    let trimmed = label.trim_end();
    if trimmed.ends_with('…') {
        return trimmed.to_owned();
    }
    if let Some(prefix) = trimmed.strip_suffix("...") {
        return format!("{prefix}…");
    }
    format!("{trimmed}…")
}

/// Maps a canonical host slot identifier to its corresponding desktop modal dialog, if any.
#[must_use]
pub fn dialog_for_slot(slot_id: &str) -> Option<ActiveDialog> {
    Some(match slot_id {
        "format.font" => ActiveDialog::Font,
        "format.paragraph" => ActiveDialog::Paragraph,
        "format.tabs" => ActiveDialog::Tabs,
        "format.bordersAndShading" => ActiveDialog::BordersAndShading,
        "paragraph.multilevelList" => ActiveDialog::MultilevelList,
        "layout.pageSetup" => ActiveDialog::PageSetup,
        "layout.lineNumbers" => ActiveDialog::LineNumbers,
        "layout.hyphenation" => ActiveDialog::Hyphenation,
        "design.pageBorders" => ActiveDialog::PageBorders,
        "table.properties" => ActiveDialog::TableProperties,
        "table.splitCell" => ActiveDialog::SplitCell,
        "table.style" | "table.editTableStyle" => ActiveDialog::TableStyle,
        "table.formula" => ActiveDialog::TableFormula,
        "table.sort" => ActiveDialog::TableSort,
        "table.convertTextToTable" => ActiveDialog::ConvertTextTable {
            table_to_text: false,
        },
        "table.convertTableToText" => ActiveDialog::ConvertTextTable {
            table_to_text: true,
        },
        "image.properties" => ActiveDialog::ImageProperties,
        "image.crop" => ActiveDialog::ImageCrop,
        "image.resize" => ActiveDialog::ImageResize,
        "shape.resize" => ActiveDialog::ShapeResize,
        "image.compress" => ActiveDialog::CompressImage,
        "insert.shape" => ActiveDialog::InsertShape,
        "insert.smartArt" => ActiveDialog::SmartArt,
        "insert.barcode" => ActiveDialog::InsertBarcode,
        "insert.oleObject" | "insert.media" => ActiveDialog::InsertMediaOle,
        "shape.properties" | "shape.editText" | "shape.linkTextBox" => {
            ActiveDialog::ShapeProperties
        }
        "insert.contentControl" | "form.properties" => ActiveDialog::ContentControl,
        "insert.hyperlink" => ActiveDialog::Hyperlink,
        "insert.bookmark" => ActiveDialog::Bookmark,
        "insert.caption" => ActiveDialog::Caption,
        "insert.tableOfFigures" => ActiveDialog::TableOfFigures,
        "insert.crossReference" => ActiveDialog::CrossReference,
        "insert.markIndexEntry" => ActiveDialog::MarkIndexEntry,
        "insert.markTcEntry" => ActiveDialog::MarkTocEntry,
        "insert.index" => ActiveDialog::InsertIndex,
        "bibliography.manageSources" => ActiveDialog::ManageSources,
        "bibliography.insertCitation" => ActiveDialog::InsertCitation,
        "zotero.addEditCitation" => ActiveDialog::ZoteroCitation,
        "zotero.documentPrefs" => ActiveDialog::ZoteroPrefs,
        "zotero.unlinkCitations" => ActiveDialog::ZoteroUnlinkConfirm,
        "master.manage" => ActiveDialog::MasterDocument,
        "master.convertToMaster" => ActiveDialog::ConvertToMasterDocument,
        "master.applyTemplateToAll" => ActiveDialog::MasterApplyTemplate,
        "insert.equation"
        | "equation.edit"
        | "equation.fraction"
        | "equation.sqrt"
        | "equation.integral"
        | "equation.sum"
        | "equation.matrix"
        | "equation.brackets"
        | "equation.superscript"
        | "equation.subscript" => ActiveDialog::Equation,
        "insert.watermark" => ActiveDialog::Watermark,
        "edit.find" => ActiveDialog::FindReplace { replace: false },
        "edit.replace" => ActiveDialog::FindReplace { replace: true },
        "edit.pasteSpecial" => ActiveDialog::PasteSpecial,
        "edit.goTo" => ActiveDialog::GoTo,
        "insert.symbol" => ActiveDialog::InsertSymbol,
        "insert.dropCap" => ActiveDialog::DropCap,
        "file.properties" => ActiveDialog::DocumentProperties,
        "file.exportMulti" => ActiveDialog::BatchExport,
        "app.settings" => ActiveDialog::Settings,
        "tools.wordCount" => ActiveDialog::WordCount,
        "tools.spelling" => ActiveDialog::Spelling,
        "tools.compliance" => ActiveDialog::Compliance,
        "tools.languagesOverview" => ActiveDialog::LanguagesOverview,
        "tools.thesaurus" => ActiveDialog::Thesaurus,
        "tools.dictionaries" => ActiveDialog::Settings,
        "tools.language" => ActiveDialog::Language,
        "tools.fontViewer" => ActiveDialog::FontViewer,
        "tools.mailMerge" => ActiveDialog::MailMerge,
        "styles.new" => ActiveDialog::NewStyle,
        "styles.modify" => ActiveDialog::ModifyStyle,
        "styles.manage" => ActiveDialog::ManageStyles,
        "compare.documents" => ActiveDialog::CompareDocuments,
        "review.merge" => ActiveDialog::MergeDocuments,
        "review.inspectPrivacy" => ActiveDialog::PrivacyInspector,
        "version.save_named" => ActiveDialog::SaveNamedVersion,
        "review.protectDocument" => ActiveDialog::ProtectDocument,
        _ => return None,
    })
}
