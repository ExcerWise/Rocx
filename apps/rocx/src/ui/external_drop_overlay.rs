use super::*;

pub(super) fn collect_hf_overlays_for_pages(
    session: &EditorSession,
    layout: &rocx_layout::DocumentLayout,
    vis_pages: &[usize],
) -> Vec<crate::ui::canvas::HeaderFooterCanvasOverlay> {
    if session.view_mode() != DocumentViewMode::PrintLayout {
        return Vec::new();
    }
    let active_story = session.selection().story();
    let mut by_sec = BTreeMap::new();
    vis_pages
        .iter()
        .filter_map(|&pidx| layout.pages.get(pidx))
        .map(|page| {
            let summary = by_sec.entry(page.section_index).or_insert_with(|| {
                rocx_store::read_section_hf_state(session.package(), page.section_index)
            });
            crate::ui::canvas::compute_header_footer_pill_rects(page, active_story, summary)
        })
        .collect()
}

pub(super) fn project_thread_anchors_from_layout(
    threads: &mut [CommentThread],
    layout: Option<&DocumentLayout>,
) {
    let mut anchors: BTreeMap<&str, (usize, f64)> = BTreeMap::new();
    if let Some(doc_layout) = layout {
        for page in doc_layout.pages.iter() {
            for anchor in &page.comment_anchors {
                anchors
                    .entry(anchor.comment_id.as_str())
                    .or_insert((page.page_index, anchor.anchor_y_pt));
            }
        }
    }
    for thread in threads {
        if let Some((page_index, y_pt)) = anchors.get(thread.root.id.as_str()).copied() {
            thread.anchor_page = Some(page_index);
            thread.anchor_y_pt = Some(y_pt);
        } else {
            thread.anchor_page = None;
            thread.anchor_y_pt = None;
        }
    }
}

/// Returns `true` when periodic `.docx` auto-save should execute without prompting.
pub(crate) fn should_auto_save_docx(
    interval: crate::profile::AutoSaveInterval,
    dirty: bool,
    requires_save_as: bool,
    opened_format: rocx_io::FormatId,
    is_read_only: bool,
    async_file_dialog_active: bool,
) -> bool {
    interval.duration().is_some()
        && dirty
        && !requires_save_as
        && opened_format == rocx_io::FormatId::Docx
        && !is_read_only
        && !async_file_dialog_active
}

/// Resolves a linked master subdocument target and spawns a new SDI window via `spawn`.
pub(crate) fn launch_master_subdoc_sdi_with(
    state: &mut DocumentWindowState,
    target_path: &str,
    spawn: impl FnOnce(&SdiLaunchSpec) -> Result<u32, NativeIoError>,
) -> bool {
    let master_source = state.session.lifecycle().source_path.as_deref();
    match resolve_master_subdoc_target(master_source, target_path) {
        Ok(resolved) => {
            let mut spec = sdi_spec_from_state(state);
            spec.open_path = Some(resolved);
            match spawn(&spec) {
                Ok(_) => {
                    state.chrome.clear_status_banner();
                    true
                }
                Err(err) => {
                    state
                        .chrome
                        .set_status_banner(crate::state::StatusBannerKind::Error, err.to_string());
                    false
                }
            }
        }
        Err(err) => {
            state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Error, err);
            false
        }
    }
}

pub(super) fn resolve_split_side_by_side_dimensions(
    sec_scroll: &ScrollHandle,
    fallback: SideBySideFallbackDims,
) -> (f64, f64) {
    let bounds = sec_scroll.bounds();
    let raw_w = f64::from(f32::from(bounds.size.width));
    let raw_h = f64::from(f32::from(bounds.size.height));
    if raw_w > 1.0 && raw_h > 1.0 {
        return subtract_scrollbar_dimensions(raw_w, raw_h);
    }
    let ruler_pad = if fallback.show_ruler {
        RULER_THICKNESS_PX
    } else {
        0.0
    };
    let total_w = if fallback.container_w_px > 1.0 {
        fallback.container_w_px
    } else {
        (fallback.primary_vp_w + ruler_pad + SCROLLBAR_THICKNESS_PX) as f32 * 2.0
            + fallback.splitter_px
    };
    let (_, right_w) = compute_split_heights(total_w, fallback.split_ratio, fallback.splitter_px);
    let sec_w = (f64::from(right_w) - ruler_pad - SCROLLBAR_THICKNESS_PX).max(1.0);
    let sec_h = fallback.primary_vp_h.max(1.0);
    (sec_w, sec_h)
}

pub(super) fn resolve_primary_viewport_dimensions(
    window: &Window,
    scroll_handle: &ScrollHandle,
    show_ruler: bool,
    split_mode: SplitViewMode,
    split_ratio: f32,
    split_container_bounds: Bounds<Pixels>,
) -> (f64, f64) {
    let bounds = scroll_handle.bounds();
    let w = f64::from(f32::from(bounds.size.width));
    let h = f64::from(f32::from(bounds.size.height));
    if w > 1.0 && h > 1.0 {
        return subtract_scrollbar_dimensions(w, h);
    }
    let win_size = window.viewport_size();
    let ruler_pad = if show_ruler { RULER_THICKNESS_PX } else { 0.0 };
    let container_w = f64::from(f32::from(split_container_bounds.size.width));
    let fallback_raw_w = if split_mode.is_side_by_side() {
        let total_w = if container_w > 1.0 {
            container_w
        } else {
            f64::from(f32::from(win_size.width))
        };
        let (left_w, _) = compute_split_heights(total_w as f32, split_ratio, 6.0);
        f64::from(left_w)
    } else {
        f64::from(f32::from(win_size.width))
    };
    let fallback_w = (fallback_raw_w - ruler_pad - SCROLLBAR_THICKNESS_PX).max(200.0);
    let fallback_h =
        (f64::from(f32::from(win_size.height)) - ruler_pad - SCROLLBAR_THICKNESS_PX - 64.0)
            .max(240.0);
    (fallback_w, fallback_h)
}

pub(super) fn resolve_split_drag_guides(
    drag_state: Option<RulerDragState>,
    primary_ruler: Option<&RulerState>,
    secondary_ruler: Option<&RulerState>,
) -> (Option<RulerDragGuide>, Option<RulerDragGuide>) {
    let Some(drag) = drag_state else {
        return (None, None);
    };
    if drag.pane.is_secondary() {
        let guide = secondary_ruler
            .or(primary_ruler)
            .map(|r| r.drag_guide_for_state(drag));
        (None, guide)
    } else {
        let guide = primary_ruler.map(|r| r.drag_guide_for_state(drag));
        (guide, None)
    }
}

pub(super) fn subtract_scrollbar_dimensions(raw_w: f64, raw_h: f64) -> (f64, f64) {
    (
        (raw_w - SCROLLBAR_THICKNESS_PX).max(1.0),
        (raw_h - SCROLLBAR_THICKNESS_PX).max(1.0),
    )
}

pub(super) fn resolve_split_bottom_dimensions(
    bot_scroll: &ScrollHandle,
    top_vp_w: f64,
    top_vp_h: f64,
    top_show_ruler: bool,
) -> (f64, f64) {
    let bounds = bot_scroll.bounds();
    let raw_w = f64::from(f32::from(bounds.size.width));
    let raw_h = f64::from(f32::from(bounds.size.height));
    let bot_w = if raw_w > 1.0 {
        (raw_w - SCROLLBAR_THICKNESS_PX).max(1.0)
    } else {
        top_vp_w
            + if top_show_ruler {
                RULER_THICKNESS_PX
            } else {
                0.0
            }
    };
    let bot_h = if raw_h > 1.0 {
        (raw_h - SCROLLBAR_THICKNESS_PX).max(top_vp_h * 0.5)
    } else {
        top_vp_h * 0.5
    };
    (bot_w, bot_h)
}

pub(super) fn resolve_viewport_dimensions(
    window: &Window,
    scroll_handle: &ScrollHandle,
    show_ruler: bool,
) -> (f64, f64) {
    let bounds = scroll_handle.bounds();
    let w = f64::from(f32::from(bounds.size.width));
    let h = f64::from(f32::from(bounds.size.height));
    if w > 1.0 && h > 1.0 {
        return subtract_scrollbar_dimensions(w, h);
    }
    let win_size = window.viewport_size();
    let ruler_pad = if show_ruler { RULER_THICKNESS_PX } else { 0.0 };
    let fallback_w =
        (f64::from(f32::from(win_size.width)) - ruler_pad - SCROLLBAR_THICKNESS_PX).max(320.0);
    let fallback_h =
        (f64::from(f32::from(win_size.height)) - ruler_pad - SCROLLBAR_THICKNESS_PX - 64.0)
            .max(240.0);
    (fallback_w, fallback_h)
}

pub(super) fn dispatch_picked_file_to_window(
    win_handle: &AnyWindowHandle,
    weak: &gpui_kit::WeakEntity<AppWorkspaceView>,
    kind: FileDialogKind,
    picked: Option<PathBuf>,
    app: &mut App,
) {
    let _ = win_handle.update(app, |_, window, app| {
        let _ = weak.update(app, |view, cx| {
            view.async_file_dialog_active = false;
            if let Some(path) = picked {
                view.apply_picked_file(kind, &path, window, cx);
            } else {
                cx.notify();
            }
        });
    });
}

pub(super) fn dispatch_picked_files_to_window(
    win_handle: &AnyWindowHandle,
    weak: &gpui_kit::WeakEntity<AppWorkspaceView>,
    kind: FileDialogKind,
    paths: Vec<PathBuf>,
    app: &mut App,
) {
    let _ = win_handle.update(app, |_, window, app| {
        let _ = weak.update(app, |view, cx| {
            view.async_file_dialog_active = false;
            if paths.is_empty() {
                cx.notify();
                return;
            }
            if kind == FileDialogKind::MasterSubDoc {
                dialogs::formatting_dialogs::apply_picked_master_subdocs(view, &paths, window, cx);
            } else if kind == FileDialogKind::Open {
                let deduped = dialogs::multi_open_dialog::dedup_paths_preserving_order(paths);
                if deduped.is_empty() {
                    cx.notify();
                    return;
                }
                if deduped.len() == 1 {
                    view.apply_picked_file(FileDialogKind::Open, &deduped[0], window, cx);
                } else {
                    view.handle_multi_open_selection(deduped, window, cx);
                }
            } else if let Some(first) = paths.first() {
                view.apply_picked_file(kind, first, window, cx);
            }
        });
    });
}

pub(super) const fn post_save_status_banner_key(outcome: &SaveOutcome) -> Option<&'static str> {
    if outcome.synced_from_markdown {
        Some("markdownSave.savedStrippedBanner")
    } else if outcome.synced_from_odt {
        Some("odtSave.savedStrippedBanner")
    } else {
        None
    }
}

pub(super) fn dispatch_save_path_to_window(
    win_handle: &AnyWindowHandle,
    weak: &gpui_kit::WeakEntity<AppWorkspaceView>,
    picked: Option<PathBuf>,
    as_template: bool,
    app: &mut App,
) {
    let _ = win_handle.update(app, |_, window, app| {
        let _ = weak.update(app, |view, cx| {
            view.async_file_dialog_active = false;
            if let Some(path) = picked {
                view.apply_saved_file(&path, as_template, window, cx);
            } else {
                view.state.pending_lifecycle_action = None;
                cx.notify();
            }
        });
    });
}

pub(super) fn dispatch_export_path_to_window(
    win_handle: &AnyWindowHandle,
    weak: &gpui_kit::WeakEntity<AppWorkspaceView>,
    picked: Option<PathBuf>,
    format: &str,
    app: &mut App,
) {
    let _ = win_handle.update(app, |_, window, app| {
        let _ = weak.update(app, |view, cx| {
            view.async_file_dialog_active = false;
            if let Some(path) = picked {
                view.apply_exported_file(&path, format, window, cx);
            } else {
                cx.notify();
            }
        });
    });
}

pub(super) fn dispatch_redacted_pdf_path_to_window(
    win_handle: &AnyWindowHandle,
    weak: &gpui_kit::WeakEntity<AppWorkspaceView>,
    picked: Option<PathBuf>,
    app: &mut App,
) {
    let _ = win_handle.update(app, |_, window, app| {
        let _ = weak.update(app, |view, cx| {
            view.async_file_dialog_active = false;
            if let Some(path) = picked {
                view.dialog_host.redaction.pending_export_path = Some(path);
                view.dialog_host.redaction.validation_error = None;
                view.dialog_host.redaction.status_message = None;
                view.open_dialog_for_kind(ActiveDialog::ExportRedactedPdf, window, cx);
            } else {
                cx.notify();
            }
        });
    });
}

pub(super) fn dispatch_extract_media_path_to_window(
    win_handle: &AnyWindowHandle,
    weak: &gpui_kit::WeakEntity<AppWorkspaceView>,
    node_id: u64,
    picked: Option<PathBuf>,
    app: &mut App,
) {
    let _ = win_handle.update(app, |_, _, app| {
        let _ = weak.update(app, |view, cx| {
            view.async_file_dialog_active = false;
            if let Some(path) = picked {
                let res = CommandId::new("media.extract")
                    .map_err(|e| rocx_commands::CommandError::BadRequest(e.to_string()))
                    .and_then(|cmd| {
                        view.state.session.execute_command(CommandRequest::new(
                            cmd,
                            serde_json::json!({
                                "nodeId": node_id,
                                "outputPath": path.to_string_lossy(),
                            }),
                        ))
                    });
                match res {
                    Ok(_) => {
                        view.dialog_host.media_ole.validation_error = None;
                        view.state.chrome.clear_status_banner();
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        if view.state.chrome.active_dialog == ActiveDialog::InsertMediaOle {
                            view.dialog_host.media_ole.validation_error = Some(msg);
                        } else {
                            view.state
                                .chrome
                                .set_status_banner(crate::state::StatusBannerKind::Error, msg);
                        }
                    }
                }
            }
            cx.notify();
        });
    });
}

pub(super) fn default_open_dir_for_kind(
    state: &DocumentWindowState,
    kind: FileDialogKind,
) -> Option<PathBuf> {
    match kind {
        FileDialogKind::NewFromTemplate | FileDialogKind::ImportStyles => {
            let lang_tag = state.effective_template_lang_tag();
            let lang_dir = state.profile.locale_templates_dir(lang_tag);
            if lang_dir.is_dir() {
                Some(lang_dir)
            } else {
                let dir = state.profile.templates_dir();
                dir.is_dir().then_some(dir)
            }
        }
        FileDialogKind::MasterTemplate => {
            let lang_tag = state.effective_template_lang_tag();
            let lang_dir = state.profile.locale_templates_dir(lang_tag);
            if lang_dir.is_dir() {
                Some(lang_dir)
            } else {
                let tpl_dir = state.profile.templates_dir();
                if tpl_dir.is_dir() {
                    Some(tpl_dir)
                } else {
                    state
                        .session
                        .lifecycle()
                        .source_path
                        .as_deref()
                        .and_then(Path::parent)
                        .map(Path::to_path_buf)
                }
            }
        }
        FileDialogKind::InstallDictionary | FileDialogKind::InstallDictionaryDic => {
            let dir = state.profile.dictionaries_dir();
            dir.is_dir().then_some(dir)
        }
        FileDialogKind::InstallCompliancePack | FileDialogKind::ExportCompliancePack => {
            let dir = state.profile.compliance_dir();
            dir.is_dir().then_some(dir)
        }
        FileDialogKind::Open
        | FileDialogKind::CompareDocx
        | FileDialogKind::MergeDocx
        | FileDialogKind::ExportRedactedPdf
        | FileDialogKind::MasterSubDoc
        | FileDialogKind::ExtractMedia => state
            .session
            .lifecycle()
            .source_path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf),
        _ => None,
    }
}

pub(super) fn open_dialog_title(kind: FileDialogKind, cat: &rocx_i18n::Catalog) -> String {
    match kind {
        FileDialogKind::Open => "Open Document".to_owned(),
        FileDialogKind::NewFromTemplate => "New from Template".to_owned(),
        FileDialogKind::InsertImage | FileDialogKind::WatermarkImage => "Insert Picture".to_owned(),
        FileDialogKind::ReplaceImage => "Replace Picture".to_owned(),
        FileDialogKind::ImportStyles => "Import Styles from Template".to_owned(),
        FileDialogKind::CompareDocx => "Compare Documents".to_owned(),
        FileDialogKind::MergeDocx => cat.translate("nativeDialog.mergeDocx"),
        FileDialogKind::ExportRedactedPdf => cat.translate("nativeDialog.exportRedactedPdf"),
        FileDialogKind::Concordance => "Select Concordance File".to_owned(),
        FileDialogKind::MailMergeData => cat.translate("nativeDialog.mailMergeData"),
        FileDialogKind::MasterSubDoc => "Add Chapter (.docx)".to_owned(),
        FileDialogKind::MasterTemplate => cat.translate("dialogs.masterTemplate.title"),
        FileDialogKind::OleAttachment => "Choose Inert Attachment".to_owned(),
        FileDialogKind::EmbeddedMedia => "Choose Audio / Video File".to_owned(),
        FileDialogKind::MediaPoster => "Choose Poster Image".to_owned(),
        FileDialogKind::InstallDictionary => "Select Hunspell Affix (.aff)".to_owned(),
        FileDialogKind::InstallDictionaryDic => "Select Hunspell Wordlist (.dic)".to_owned(),
        FileDialogKind::InstallCompliancePack => {
            "Select Compliance Rule Package (.json)".to_owned()
        }
        FileDialogKind::ExportCompliancePack => cat.translate("compliance.exportPack"),
        FileDialogKind::ImportEditionLicense => "Select License File (.rocxlic)".to_owned(),
        _ => "Choose File".to_owned(),
    }
}

pub(super) fn can_toggle_image_crop_mode(session: &EditorSession) -> bool {
    let crop_enabled = CommandId::new("image.crop")
        .ok()
        .is_some_and(|id| session.can_execute(&id).enabled);
    crop_enabled
        && !is_canvas_read_only(session)
        && session.view_mode() != DocumentViewMode::Outline
}

pub(super) fn should_exit_image_crop_mode(session: &EditorSession) -> bool {
    !can_toggle_image_crop_mode(session)
}

pub(crate) fn reconcile_image_crop_mode(
    crop_mode: &mut bool,
    prev_selected: Option<NodeId>,
    current_selected: Option<NodeId>,
    session: &EditorSession,
) {
    if prev_selected != current_selected || should_exit_image_crop_mode(session) {
        *crop_mode = false;
    }
}

pub(crate) fn selected_picture_node_for_sidebar(session: &EditorSession) -> Option<NodeId> {
    let node_id = session.selection().selected_drawing()?;
    if rocx_commands::selected_drawing_is_shape(session)
        || rocx_commands::selected_drawing_is_smartart(session)
        || rocx_commands::selected_drawing_is_media_or_ole(session)
    {
        return None;
    }
    Some(node_id)
}

pub(super) fn append_live_regions<E: gpui_kit::ParentElement>(
    el: E,
    announcer: &A11yLiveAnnouncer,
) -> E {
    el.child(A11yLiveRegionElement::new(
        A11yLivePriority::Polite,
        announcer
            .active_text(A11yLivePriority::Polite)
            .unwrap_or(""),
    ))
    .child(A11yLiveRegionElement::new(
        A11yLivePriority::Assertive,
        announcer
            .active_text(A11yLivePriority::Assertive)
            .unwrap_or(""),
    ))
}

pub(super) fn check_image_drop_permitted(state: &DocumentWindowState) -> Result<(), String> {
    if is_canvas_read_only(&state.session) || state.session.view_mode() == DocumentViewMode::Outline
    {
        return Err(catalog(state.session.locale()).translate("canvas.dropImageReadOnly"));
    }
    if let Ok(cmd_id) = CommandId::new("image.insert") {
        let can = state.session.can_execute(&cmd_id);
        if !can.enabled {
            return Err(if can.reason.is_empty() {
                catalog(state.session.locale()).translate("canvas.dropImageReadOnly")
            } else {
                can.reason
            });
        }
    }
    Ok(())
}

pub(super) fn insert_dropped_images(
    state: &mut DocumentWindowState,
    images: &[PathBuf],
) -> (bool, Option<String>) {
    let mut inserted_any = false;
    let mut insert_error: Option<String> = None;
    for img_path in images {
        match execute_insert_image(state, img_path) {
            Ok(()) => inserted_any = true,
            Err(err) => {
                insert_error = Some(err.to_string());
                break;
            }
        }
    }
    (inserted_any, insert_error)
}

/// Validates and executes externally dropped OS `paths` against `state` without discarding
/// unsaved edits or performing partial mutations on rejected files.
pub fn execute_dropped_paths_on_state(
    state: &mut DocumentWindowState,
    paths: &[PathBuf],
    drop_page_hit: Option<(usize, (f64, f64))>,
) -> DroppedPathsExecOutcome {
    let plan = classify_dropped_paths(paths, state.session.sandbox());
    let rejected_banner = (!plan.rejected.is_empty())
        .then(|| format_rejected_drops_banner(&plan.rejected, state.session.locale()));

    if let Some(doc_path) = plan.documents.into_iter().next() {
        state.chrome.set_status_banner_opt(
            crate::state::StatusBannerKind::Warning,
            rejected_banner.clone(),
        );
        return DroppedPathsExecOutcome::OpenDocument {
            path: doc_path,
            rejected_banner,
        };
    }
    if plan.images.is_empty() {
        if let Some(msg) = rejected_banner {
            state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Warning, msg);
        }
        return DroppedPathsExecOutcome::NoOp;
    }
    if let Err(reason) = check_image_drop_permitted(state) {
        state
            .chrome
            .set_status_banner(crate::state::StatusBannerKind::Error, reason);
        return DroppedPathsExecOutcome::NoOp;
    }

    let prev_selection = state.session.selection().clone();
    if let Some((page_idx, page_pt)) = drop_page_hit {
        let _ = hit_test_and_select_at_page_point(&mut state.session, page_idx, page_pt, false);
        if let Err(reason) = check_image_drop_permitted(state) {
            let _ = state.session.set_selection(prev_selection);
            state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Error, reason);
            return DroppedPathsExecOutcome::NoOp;
        }
    }

    let (inserted_any, insert_error) = insert_dropped_images(state, &plan.images);
    if !inserted_any {
        let _ = state.session.set_selection(prev_selection);
    }
    if let Some(err) = insert_error {
        state
            .chrome
            .set_status_banner(crate::state::StatusBannerKind::Error, err);
    } else if let Some(warn) = rejected_banner {
        state
            .chrome
            .set_status_banner(crate::state::StatusBannerKind::Warning, warn);
    } else {
        state.chrome.clear_status_banner();
    }
    if inserted_any {
        DroppedPathsExecOutcome::InsertedImages
    } else {
        DroppedPathsExecOutcome::NoOp
    }
}

pub(super) fn render_external_drop_overlay(
    locale: Locale,
    read_only_images: bool,
    cx: &App,
) -> AnyElement {
    let cat = catalog(locale);
    let title = cat.translate("canvas.dropFilesTitle");
    let subtitle = if read_only_images {
        cat.translate("canvas.dropFilesReadOnly")
    } else {
        cat.translate("canvas.dropFilesSubtitle")
    };
    let mut backdrop = cx.theme().accent;
    backdrop.a = 0.12;
    let mut card_bg = cx.theme().background;
    card_bg.a = 0.94;

    div()
        .id("workspace-external-drop-overlay")
        .absolute()
        .inset_0()
        .bg(backdrop)
        .border_2()
        .border_color(cx.theme().primary)
        .flex()
        .items_center()
        .justify_center()
        .p_6()
        .child(
            v_flex()
                .items_center()
                .gap_2()
                .px_6()
                .py_4()
                .rounded_lg()
                .bg(card_bg)
                .border_1()
                .border_color(cx.theme().primary)
                .shadow_md()
                .child(
                    lucide_15_icon(IconName::FilePlus)
                        .size(px(28.0))
                        .text_color(cx.theme().primary),
                )
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(cx.theme().foreground)
                        .child(title),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(subtitle),
                ),
        )
        .into_any_element()
}

pub(super) fn check_session_command_enabled(session: &EditorSession, id: &'static str) -> bool {
    let Ok(cmd_id) = CommandId::new(id) else {
        return false;
    };
    session.can_execute(&cmd_id).enabled
}

pub(super) fn find_cached_comment_text(threads: &[CommentThread], comment_id: &str) -> String {
    for thread in threads {
        if thread.root.id == comment_id {
            return thread.root.text.clone();
        }
        if let Some(reply) = thread.replies.iter().find(|r| r.id == comment_id) {
            return reply.text.clone();
        }
    }
    String::new()
}

pub(crate) fn resolve_document_paper_color(pkg: &OoxmlPackage) -> Rgba8 {
    let display_bg = settings_part_id(pkg)
        .and_then(|sid| pkg.part(&sid))
        .and_then(|part| {
            part.root
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("displayBackgroundShape"))
        })
        .is_some_and(|e| !matches!(e.wml_attr("val"), Some("0" | "false" | "off")));
    if !display_bg {
        return Rgba8::WHITE;
    }
    let Some(raw) = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("background"))
        .and_then(|e| e.wml_attr("color"))
    else {
        return Rgba8::WHITE;
    };
    let hex = raw.trim().strip_prefix('#').unwrap_or(raw.trim());
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Rgba8::WHITE;
    }
    let Ok(r) = u8::from_str_radix(&hex[0..2], 16) else {
        return Rgba8::WHITE;
    };
    let Ok(g) = u8::from_str_radix(&hex[2..4], 16) else {
        return Rgba8::WHITE;
    };
    let Ok(b) = u8::from_str_radix(&hex[4..6], 16) else {
        return Rgba8::WHITE;
    };
    Rgba8::rgb(r, g, b)
}
