use super::*;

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
        ActiveDialog::ExportRedactedPdf => "export_redacted_pdf",
        ActiveDialog::ExportLossPrompt => "export_loss_prompt",
        ActiveDialog::ColorPicker => "color_picker",
        ActiveDialog::BatchExport => "batch_export",
        ActiveDialog::ImportNotices => "import_notices",
        ActiveDialog::FontViewer => "font_viewer",
        ActiveDialog::MailMerge => "mail_merge",
        ActiveDialog::UpdateCheck => "update_check",
        ActiveDialog::LibraryBatchRename => "library_batch_rename",
        ActiveDialog::RenameWorkspace => "rename_workspace",
        ActiveDialog::ZoteroCitation => "zotero_citation",
        ActiveDialog::ZoteroPrefs => "zotero_prefs",
        ActiveDialog::ZoteroUnlinkConfirm => "zotero_unlink_confirm",
    }
}

/// Returns whether a native dialog window may be resized by the user.
///
/// Dialog windows are fixed-size by default so every panel fits without scrollbars.
/// Add manual exceptions here only for dialogs whose content intentionally scales with window size.
#[must_use]
pub(crate) const fn dialog_is_resizable(dialog: &ActiveDialog) -> bool {
    matches!(
        dialog,
        ActiveDialog::Print
            | ActiveDialog::ImportNotices
            | ActiveDialog::Settings
            | ActiveDialog::Paragraph
            | ActiveDialog::Tabs
            | ActiveDialog::ManageSources
            | ActiveDialog::PrivacyInspector
            | ActiveDialog::BatchExport
    )
}

pub(super) const fn dialog_default_height_for_kind(dialog: &ActiveDialog) -> f32 {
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
        ActiveDialog::ManageStyles => 620.0,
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
        ActiveDialog::ExportRedactedPdf => 380.0,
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
        ActiveDialog::ZoteroCitation => zotero_dialogs::ZOTERO_CITATION_DIALOG_HEIGHT_PX,
        ActiveDialog::ZoteroPrefs => zotero_dialogs::ZOTERO_PREFS_DIALOG_HEIGHT_PX,
        ActiveDialog::ZoteroUnlinkConfirm => zotero_dialogs::ZOTERO_UNLINK_DIALOG_HEIGHT_PX,
        ActiveDialog::Compliance => compliance_dialog::COMPLIANCE_DIALOG_HEIGHT_PX,
        ActiveDialog::ComplianceCorrect => compliance_dialog::COMPLIANCE_CORRECT_DIALOG_HEIGHT_PX,
        ActiveDialog::LanguagesOverview => {
            languages_overview_dialog::LANGUAGES_OVERVIEW_DIALOG_HEIGHT_PX
        }
        ActiveDialog::EditionAction => edition_action_dialog::EDITION_ACTION_DIALOG_HEIGHT_PX,
        ActiveDialog::LibraryBatchRename => library_rename_dialog::LIBRARY_RENAME_DIALOG_HEIGHT_PX,
        ActiveDialog::RenameWorkspace => rename_workspace_dialog::RENAME_WORKSPACE_DIALOG_HEIGHT_PX,
        ActiveDialog::WordCount => find_replace::WORD_COUNT_DIALOG_HEIGHT_PX,
        ActiveDialog::Language => 540.0,
        ActiveDialog::SplitCell
        | ActiveDialog::SaveNamedVersion
        | ActiveDialog::UnsavedChangesPrompt => 220.0,
        _ => 480.0,
    }
}

pub(super) fn resolve_dialog_window_title(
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
    } else if dialog == ActiveDialog::RenameWorkspace {
        ws.state
            .edition_hooks
            .workspace_menu(&ws.state.session)
            .map_or_else(
                || dialog_title_for_kind(&dialog, cat),
                |m| m.rename_title.to_owned(),
            )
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

pub(super) fn collect_display_work_areas(
    cx: &App,
) -> (Vec<gpui_kit::DisplayId>, Vec<DisplayWorkArea>) {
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

pub(super) fn read_window_placement(win: &Window, cx: &App) -> Option<DialogWindowPlacement> {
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

pub(super) const MODELESS_EDITION_PERSISTENCE_KEY: &str = "edition_action_modeless";

pub(super) fn capture_dialog_placement_from_window(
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

pub(super) fn capture_modeless_edition_placement_from_window(
    ws: &mut AppWorkspaceView,
    win: &Window,
    cx: &App,
) {
    if let Some(placed) = read_window_placement(win, cx) {
        ws.state
            .settings
            .dialog_positions
            .insert(MODELESS_EDITION_PERSISTENCE_KEY.to_owned(), placed);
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

pub(super) fn persist_and_close_modeless_edition_window(
    ws: &mut AppWorkspaceView,
    current_window: &mut Window,
    cx: &mut App,
) {
    ws.dialog_host.cancel_pending_modeless_edition_mount();
    ws.dialog_host
        .clear_restore_modeless_edition_on_modal_close();
    if let Some(handle) = ws.dialog_host.modeless_edition_window_handle.take() {
        if handle == current_window.window_handle() {
            capture_modeless_edition_placement_from_window(ws, current_window, cx);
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
            if let Some(placed) = captured {
                ws.state
                    .settings
                    .dialog_positions
                    .insert(MODELESS_EDITION_PERSISTENCE_KEY.to_owned(), placed);
            }
            let _ = ws.state.sync_and_persist_settings();
        }
    }
}

pub(crate) fn persist_and_close_all_dialog_windows(
    ws: &mut AppWorkspaceView,
    current_window: &mut Window,
    cx: &mut App,
) {
    persist_and_close_dialog_window(ws, current_window, cx);
    ws.dialog_host.modeless_edition_action.forget_thumbnails();
    persist_and_close_modeless_edition_window(ws, current_window, cx);
}

pub(super) fn close_modeless_edition_dialog(
    ws: &mut AppWorkspaceView,
    current_window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    ws.dialog_host.modeless_edition_action.forget_thumbnails();
    persist_and_close_modeless_edition_window(ws, current_window, cx);
    if ws.dialog_host.dialog_window_handle.is_none() {
        focus_workspace_canvas_deferred(ws, current_window, cx);
    }
    cx.notify();
}

pub(super) fn focus_after_modal_dialog_close(
    ws: &mut AppWorkspaceView,
    current_window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    if ws.state.chrome.active_dialog != ActiveDialog::None {
        return;
    }
    if ws
        .dialog_host
        .take_restore_modeless_edition_on_modal_close()
        && let Some(inspector_handle) = ws.dialog_host.modeless_edition_window_handle
        && inspector_handle != current_window.window_handle()
    {
        ws.keytips.reset();
        ws.classic_menu.clear_popup();
        let ws_handle = ws.dialog_host.workspace_window_handle;
        let weak = cx.entity().downgrade();
        cx.defer(move |app| {
            let _ = weak.update(app, |view, view_cx| {
                #[cfg(target_os = "windows")]
                view.alt_tracker.ignore_synthetic_alt();
                view.keytips.reset();
                view.classic_menu.clear_popup();
                view_cx.notify();
            });
            if inspector_handle
                .update(app, |_, win, _| win.activate_window())
                .is_err()
            {
                let _ = weak.update(app, |view, _| {
                    if view.dialog_host.modeless_edition_window_handle == Some(inspector_handle) {
                        view.dialog_host.modeless_edition_window_handle = None;
                    }
                });
                if let Some(ws_handle) = ws_handle {
                    let _ = ws_handle.update(app, |_, win, _| win.activate_window());
                }
            }
        });
        return;
    }
    focus_workspace_canvas_deferred(ws, current_window, cx);
}

pub(in super::super) fn run_on_workspace_window<F>(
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

/// Returns `true` when closing a modal dialog should focus the workspace root rather than
/// the document canvas (because a full-window overlay is currently displayed instead of the canvas).
#[must_use]
pub(crate) const fn dialog_close_returns_to_workspace_root(
    chrome: &crate::state::DesktopChromeState,
) -> bool {
    chrome.start_screen.visible || chrome.document_library.visible || chrome.backstage_open
}

pub(super) fn focus_workspace_canvas_deferred(
    ws: &mut AppWorkspaceView,
    current_window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    ws.keytips.reset();
    ws.classic_menu.clear_popup();
    if ws.dialog_host.take_suppress_workspace_reactivation() {
        ws.alt_tracker.cancel();
        return;
    }
    let target_focus = if dialog_close_returns_to_workspace_root(&ws.state.chrome) {
        ws.focus_handle.clone()
    } else {
        ws.canvas_view.read(cx).focus_handle(cx)
    };
    if let Some(ws_handle) = ws.dialog_host.workspace_window_handle {
        if ws_handle == current_window.window_handle() {
            ws.alt_tracker.cancel();
            current_window.focus(&target_focus, cx);
        } else {
            let weak = cx.entity().downgrade();
            cx.defer(move |app| {
                let _ = ws_handle.update(app, |_, win, app| {
                    let _ = weak.update(app, |view, view_cx| {
                        // `gpui-pre-windows`'s `WindowsWindow::activate()` calls
                        // `SendInput([VK_MENU down, VK_MENU up])` to work around Win32
                        // `SetForegroundWindow` rules. Suppress that synthetic Alt pair so
                        // closing a dialog does not leave Ribbon KeyTips or Classic Menus active.
                        #[cfg(target_os = "windows")]
                        view.alt_tracker.ignore_synthetic_alt();
                        view.keytips.reset();
                        view.classic_menu.clear_popup();
                        view_cx.notify();
                    });
                    win.activate_window();
                    win.focus(&target_focus, app);
                });
            });
        }
    } else {
        ws.alt_tracker.cancel();
        current_window.focus(&target_focus, cx);
    }
}

pub(super) fn is_bare_f1_keystroke(ks: &gpui_kit::Keystroke) -> bool {
    ks.key.eq_ignore_ascii_case("f1")
        && !ks.modifiers.shift
        && !ks.modifiers.control
        && !ks.modifiers.alt
        && !ks.modifiers.platform
}

pub(super) const fn should_bypass_dialog_shortcuts(
    dialog: ActiveDialog,
    capturing_shortcut: bool,
) -> bool {
    matches!(
        dialog,
        ActiveDialog::Settings | ActiveDialog::NewStyle | ActiveDialog::ModifyStyle
    ) && capturing_shortcut
}

pub(super) fn open_deferred_dialog_window(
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
    let open_task = gpui_kit::open_window(options, app, move |dialog_window, cx| {
        let mut first_key = None;
        let still_current = ws_for_window.update(cx, |ws, ws_cx| {
            if !ws.dialog_host.is_pending_mount_current(dialog, mount_gen)
                || ws.state.chrome.active_dialog != dialog
            {
                return false;
            }
            ws.dialog_host.inputs.clear();
            ws.dialog_host._subs.clear();
            // The picker subscriptions belonged to the previous dialog window.
            ws.dialog_host.date_pickers.clear();
            first_key = prepare_dialog_state_and_inputs(ws, dialog, dialog_window, ws_cx);
            ws.dialog_host.mounted_dialog = dialog;
            if dialog == ActiveDialog::Print {
                ws.schedule_print_preview_render(dialog_window, ws_cx);
            } else if dialog == ActiveDialog::ConvertToMasterDocument {
                ws.schedule_convert_master_thumbnails(ws_cx);
            }
            true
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

        if still_current {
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
        }

        dialog_view
    });

    app.spawn(async move |cx| {
        let opened = open_task.await;
        cx.update(|app| match opened {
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
                        ws.state.chrome.set_status_banner(
                            crate::state::StatusBannerKind::Error,
                            err.to_string(),
                        );
                    }
                    ws_cx.notify();
                });
            }
        });
    })
    .detach();
}

pub(super) fn open_deferred_modeless_edition_window(
    weak: WeakEntity<AppWorkspaceView>,
    mount_gen: u64,
    options: WindowOptions,
    app: &mut App,
) {
    let Some(workspace_entity) = weak.upgrade() else {
        return;
    };
    let is_current = workspace_entity
        .read(app)
        .dialog_host
        .is_pending_modeless_edition_mount_current(mount_gen);
    if !is_current {
        return;
    }

    let ws_for_window = workspace_entity.clone();
    let weak_for_window = weak.clone();
    let open_task = gpui_kit::open_window(options, app, move |dialog_window, cx| {
        let w_close = weak_for_window.clone();
        dialog_window.on_window_should_close(cx, move |win, app| {
            let _ = w_close.update(app, |ws, ws_cx| {
                capture_modeless_edition_placement_from_window(ws, win, ws_cx);
                let _ = ws.state.sync_and_persist_settings();
                if ws.dialog_host.modeless_edition_window_handle == Some(win.window_handle()) {
                    ws.dialog_host.modeless_edition_window_handle = None;
                }
                ws.dialog_host.cancel_pending_modeless_edition_mount();
                ws.dialog_host
                    .clear_restore_modeless_edition_on_modal_close();
                if ws.dialog_host.dialog_window_handle.is_none() {
                    focus_workspace_canvas_deferred(ws, win, ws_cx);
                }
                ws_cx.notify();
            });
            true
        });

        let dialog_view = cx.new(|cx| DialogWindowView::new_modeless_edition(ws_for_window, cx));
        let dialog_focus = dialog_view.read(cx).focus_handle(cx);
        dialog_window.defer(cx, move |win, app| {
            win.focus(&dialog_focus, app);
        });

        dialog_view
    });

    app.spawn(async move |cx| {
        let opened = open_task.await;
        cx.update(|app| match opened {
            Ok((handle, _)) => {
                let kept = workspace_entity.update(app, |ws, ws_cx| {
                    let kept = ws
                        .dialog_host
                        .finish_modeless_edition_mount(mount_gen, handle);
                    ws_cx.notify();
                    kept
                });
                if !kept {
                    let _ = handle.update(app, |_, win, _| win.remove_window());
                }
            }
            Err(err) => {
                workspace_entity.update(app, |ws, ws_cx| {
                    if ws.dialog_host.fail_modeless_edition_mount(mount_gen) {
                        ws.state.chrome.set_status_banner(
                            crate::state::StatusBannerKind::Error,
                            err.to_string(),
                        );
                    }
                    ws_cx.notify();
                });
            }
        });
    })
    .detach();
}

pub(super) fn ensure_dialog_input(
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

pub(in super::super) fn sync_input_pair(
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
