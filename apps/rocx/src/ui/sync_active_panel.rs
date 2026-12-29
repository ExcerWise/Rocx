use super::*;

pub(crate) fn backstage_template_card_subtitle(path: &Path, lang_tag: &str) -> String {
    if let Some(file_name) = path.file_name().and_then(|s| s.to_str())
        && let Some(meta) = gallery_template_metadata_by_filename(lang_tag, file_name)
    {
        return format!("{} · {}", meta.category, meta.format_label);
    }
    path.display().to_string()
}

pub(crate) fn order_backstage_template_paths(templates: &[PathBuf]) -> Vec<Option<PathBuf>> {
    let mut out = Vec::new();
    let mut normal_disk: Option<PathBuf> = None;
    let mut others = Vec::new();
    for path in templates {
        let is_normal = path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("Normal.dotx"));
        if is_normal && normal_disk.is_none() {
            normal_disk = Some(path.clone());
        } else {
            others.push(path.clone());
        }
    }
    out.push(normal_disk);
    for path in others {
        if out.len() >= MAX_TEMPLATE_PREVIEWS {
            break;
        }
        out.push(Some(path));
    }
    out
}

pub(crate) fn apply_redaction_preview_to_paint_options(
    opts: &mut PaintOptions,
    state: &DocumentWindowState,
    layout: &rocx_layout::DocumentLayout,
    pkg: &OoxmlPackage,
) {
    let preview_active = state.chrome.show_redaction_preview;
    let marks = state.session.redaction_marks();
    if preview_active && state.session.view_mode() != DocumentViewMode::PrintPreview {
        opts.redaction_rects = canvas::resolve_redaction_preview_rects(layout, pkg, marks);
        opts.redaction_preview_mode = !opts.redaction_rects.is_empty();
    } else {
        opts.redaction_rects.clear();
        opts.redaction_preview_mode = false;
    }
}

pub(super) fn document_identity_changed(
    before: &ControlPollMarker,
    after: &ControlPollMarker,
) -> bool {
    after.revision != before.revision
        || after.view_mode != before.view_mode
        || (f64::from_bits(after.zoom_bits) - f64::from_bits(before.zoom_bits)).abs() > f64::EPSILON
        || after.source_path != before.source_path
        || after.display_name != before.display_name
        || after.document_id != before.document_id
        || after.layout_ptr != before.layout_ptr
}

pub(super) fn document_replaced(before: &ControlPollMarker, after: &ControlPollMarker) -> bool {
    if after.document_id != before.document_id {
        return true;
    }
    if after.saved_revision == RevisionId(u64::MAX) {
        return false;
    }
    if after.revision < before.revision || after.saved_revision < before.saved_revision {
        return true;
    }
    !after.dirty
        && after.revision == RevisionId(0)
        && after.saved_revision == RevisionId(0)
        && after.layout_ptr.is_none()
        && after.main_part_ptr != before.main_part_ptr
}

pub(super) const fn is_document_switch_file_dialog(kind: FileDialogKind) -> bool {
    matches!(kind, FileDialogKind::Open | FileDialogKind::NewFromTemplate)
}

pub(super) fn bump_version_history_epoch_fields(
    version_refresh_epoch: &mut u64,
    version_pane_key: &mut Option<VersionPaneKey>,
) {
    *version_refresh_epoch = version_refresh_epoch.wrapping_add(1);
    *version_pane_key = None;
}

pub(super) fn clear_version_pane_inline_fields(
    renaming_version_id: &mut Option<String>,
    version_focus_rename: &mut bool,
    version_status_notice: &mut Option<String>,
) {
    *renaming_version_id = None;
    *version_focus_rename = false;
    *version_status_notice = None;
}

pub(super) fn apply_version_pane_control_effects(
    effects: ControlDrainEffects,
    version_refresh_epoch: &mut u64,
    version_pane_key: &mut Option<VersionPaneKey>,
    renaming_version_id: &mut Option<String>,
    version_focus_rename: &mut bool,
    version_status_notice: &mut Option<String>,
) {
    if effects.processed_change || effects.version_history_changed {
        bump_version_history_epoch_fields(version_refresh_epoch, version_pane_key);
    }
    if effects.processed_change && effects.document_replaced {
        clear_version_pane_inline_fields(
            renaming_version_id,
            version_focus_rename,
            version_status_notice,
        );
    }
}

pub(super) fn review_state_changed(before: &ControlPollMarker, after: &ControlPollMarker) -> bool {
    after.track_revisions != before.track_revisions
        || after.markup_mode != before.markup_mode
        || after.markup_filter_hash != before.markup_filter_hash
        || after.active_change_id != before.active_change_id
        || after.active_comment_id != before.active_comment_id
        || after.reviewing_pane_open != before.reviewing_pane_open
        || after.comments_pane_open != before.comments_pane_open
        || after.version_history_pane_open != before.version_history_pane_open
        || after.redaction_pane_open != before.redaction_pane_open
        || after.redaction_fingerprint != before.redaction_fingerprint
        || after.has_pending_compare != before.has_pending_compare
        || after.dark_canvas != before.dark_canvas
        || after.show_gridlines != before.show_gridlines
        || after.snap_to_grid != before.snap_to_grid
        || after.show_baseline_grid != before.show_baseline_grid
        || after.show_boundaries != before.show_boundaries
        || after.grid_spacing_bits != before.grid_spacing_bits
        || after.baseline_step_bits != before.baseline_step_bits
}

pub(super) fn should_invalidate_after_control_drain(
    before: &ControlPollMarker,
    session: &EditorSession,
) -> bool {
    if session.cached_layout().is_none() {
        return true;
    }
    let after = ControlPollMarker::capture(session);
    document_identity_changed(before, &after) || review_state_changed(before, &after)
}

pub(super) fn drain_control_bridge_into_state(
    control: &mut ControlBridge,
    state: &mut DocumentWindowState,
) -> ControlDrainEffects {
    state.chrome.sync_from_legacy_active_panel_if_diverged();
    crate::state::sync_session_review_panes_to_docks(&mut state.session, &state.chrome.pane_layout);
    let before = ControlPollMarker::capture(&state.session);
    let before_dir = state.session.direction();
    let processed = control.drain_pending(&mut state.session);
    if processed == 0 {
        return ControlDrainEffects::default();
    }
    let after_drain = ControlPollMarker::capture(&state.session);
    let version_history_changed = control.check_version_store_changed(&state.session);
    if after_drain == before {
        return ControlDrainEffects {
            version_history_changed,
            ..ControlDrainEffects::default()
        };
    }
    state.sync_chrome_from_session();
    sync_active_panel_after_control_drain(
        &before,
        &after_drain,
        &mut state.chrome,
        &mut state.session,
    );
    let after = ControlPollMarker::capture(&state.session);
    if after.chrome_mode != before.chrome_mode || after.locale != before.locale {
        let _ = state.sync_and_persist_settings();
    }
    ControlDrainEffects {
        processed_change: true,
        clear_classic_popup: state.chrome.chrome_mode != ChromeMode::ClassicMenus,
        direction_changed: state.session.direction() != before_dir,
        invalidate_caches: should_invalidate_after_control_drain(&before, &state.session),
        version_history_changed,
        document_replaced: document_replaced(&before, &after),
    }
}

pub(super) fn sync_active_panel_after_control_drain(
    before: &ControlPollMarker,
    after: &ControlPollMarker,
    chrome: &mut DesktopChromeState,
    session: &mut EditorSession,
) {
    chrome.sync_from_legacy_active_panel_if_diverged();
    let panes = [
        (
            before.comments_pane_open,
            after.comments_pane_open,
            ActivePanel::Comments,
        ),
        (
            before.reviewing_pane_open,
            after.reviewing_pane_open,
            ActivePanel::Reviewing,
        ),
        (
            before.version_history_pane_open,
            after.version_history_pane_open,
            ActivePanel::VersionHistory,
        ),
        (
            before.redaction_pane_open,
            after.redaction_pane_open,
            ActivePanel::Redaction,
        ),
    ];
    let mut changed = false;
    for &(was_open, is_open, panel) in &panes {
        if was_open
            && !is_open
            && crate::ui::side_panes::close_panel_in_layout(&mut chrome.pane_layout, panel)
        {
            changed = true;
        }
    }
    for &(was_open, is_open, panel) in &panes {
        if !was_open && is_open && !chrome.pane_layout.contains(panel) {
            let dock = crate::ui::side_panes::default_dock_for_panel(panel);
            crate::ui::side_panes::open_panel_in_dock(&mut chrome.pane_layout, panel, dock);
            changed = true;
        }
    }
    chrome.sync_primary_active_panel();
    let matches_active = after.comments_pane_open
        == chrome.pane_layout.contains(ActivePanel::Comments)
        && after.reviewing_pane_open == chrome.pane_layout.contains(ActivePanel::Reviewing)
        && after.version_history_pane_open
            == chrome.pane_layout.contains(ActivePanel::VersionHistory)
        && after.redaction_pane_open == chrome.pane_layout.contains(ActivePanel::Redaction);
    if changed || !matches_active {
        crate::state::sync_session_review_panes_to_docks(session, &chrome.pane_layout);
    }
}

pub(super) fn set_backstage_open_state(
    chrome: &mut DesktopChromeState,
    open: bool,
    backstage_templates_loaded: &mut bool,
) -> Option<BackstageFocusTarget> {
    if open {
        chrome.backstage_open = true;
        chrome.backstage_section = BackstageSection::Overview;
        chrome.ribbon_flyout_tab = None;
        *backstage_templates_loaded = false;
        Some(BackstageFocusTarget::WorkspaceRoot)
    } else if chrome.backstage_open {
        chrome.backstage_open = false;
        chrome.backstage_section = BackstageSection::Overview;
        Some(BackstageFocusTarget::Canvas)
    } else {
        None
    }
}

pub(super) fn dismiss_start_screen_state(
    chrome: &mut DesktopChromeState,
) -> Option<BackstageFocusTarget> {
    let mut dismissed = false;
    if chrome.start_screen.visible {
        chrome.start_screen.visible = false;
        dismissed = true;
    }
    if chrome.document_library.visible {
        chrome.document_library.visible = false;
        chrome.document_library.return_to_start_screen = false;
        chrome.document_library.selected_paths.clear();
        chrome.document_library.anchor_path = None;
        dismissed = true;
    }
    dismissed.then_some(BackstageFocusTarget::Canvas)
}

pub(crate) fn save_start_screen_settings_state(
    state: &mut DocumentWindowState,
) -> Result<(), crate::profile::ProfileError> {
    let res = state.sync_and_persist_settings();
    state.chrome.start_screen.selected_category = StartScreenCategory::All;
    res
}

pub(super) fn select_ribbon_tab_state(
    chrome: &mut DesktopChromeState,
    tab_id: &'static str,
    backstage_templates_loaded: &mut bool,
) -> Option<BackstageFocusTarget> {
    if tab_id == "file" {
        set_backstage_open_state(chrome, !chrome.backstage_open, backstage_templates_loaded)
    } else if chrome.ribbon_collapsed {
        if chrome.ribbon_flyout_tab == Some(tab_id) {
            chrome.ribbon_flyout_tab = None;
        } else {
            chrome.active_ribbon_tab = tab_id;
            chrome.ribbon_flyout_tab = Some(tab_id);
        }
        set_backstage_open_state(chrome, false, backstage_templates_loaded)
    } else {
        chrome.active_ribbon_tab = tab_id;
        chrome.ribbon_flyout_tab = None;
        set_backstage_open_state(chrome, false, backstage_templates_loaded)
    }
}

pub(crate) const fn view_mode_slot_id(mode: DocumentViewMode) -> &'static str {
    match mode {
        DocumentViewMode::PrintLayout => "view.printLayout",
        DocumentViewMode::WebLayout => "view.webLayout",
        DocumentViewMode::Draft => "view.draftView",
        DocumentViewMode::Outline => "view.outlineView",
        DocumentViewMode::ReadMode => "view.readMode",
        DocumentViewMode::PrintPreview => "view.printPreview",
    }
}

/// Computes non-negative `(top_height_px, bottom_height_px)` for Word-style horizontal split view.
///
/// Clamps `ratio` to `0.20..=0.80` (defaulting non-finite or non-positive values to `0.50`),
/// subtracts `divider_px.max(0.0)` safely, and guarantees `top + bottom <= total_h_px.max(0.0)`.
#[must_use]
pub fn compute_split_heights(total_h_px: f32, ratio: f32, divider_px: f32) -> (f32, f32) {
    if !total_h_px.is_finite() || total_h_px <= 0.0 {
        return (0.0, 0.0);
    }
    let safe_div = if divider_px.is_finite() && divider_px > 0.0 {
        divider_px.min(total_h_px)
    } else {
        0.0
    };
    let avail = (total_h_px - safe_div).max(0.0);
    if avail <= 0.0 {
        return (0.0, 0.0);
    }
    let safe_ratio = if ratio.is_finite() && ratio > 0.0 {
        ratio.clamp(0.20, 0.80)
    } else {
        0.50
    };
    let top = (avail * safe_ratio).floor().clamp(0.0, avail);
    let bottom = (avail - top).max(0.0);
    (top, bottom)
}

#[must_use]
pub(crate) fn compute_split_ratio_from_pointer(
    top_y_px: f32,
    total_h_px: f32,
    pointer_y_px: f32,
) -> f32 {
    if !top_y_px.is_finite()
        || !total_h_px.is_finite()
        || !pointer_y_px.is_finite()
        || total_h_px <= 1.0
    {
        return 0.50;
    }
    ((pointer_y_px - top_y_px) / total_h_px).clamp(0.20, 0.80)
}

#[must_use]
pub(crate) fn select_split_scroll_handle<'a>(
    split_active: bool,
    active_pane: SplitPaneFocus,
    top: &'a ScrollHandle,
    bottom: &'a ScrollHandle,
) -> &'a ScrollHandle {
    if split_active && active_pane == SplitPaneFocus::Bottom {
        bottom
    } else {
        top
    }
}

#[must_use]
pub(crate) const fn rendered_split_view_mode(session: &EditorSession) -> SplitViewMode {
    if matches!(
        session.view_mode(),
        DocumentViewMode::ReadMode | DocumentViewMode::PrintPreview | DocumentViewMode::Outline
    ) {
        SplitViewMode::None
    } else {
        session.split_view_mode()
    }
}

#[must_use]
pub(crate) const fn is_split_view_rendered(session: &EditorSession) -> bool {
    rendered_split_view_mode(session).is_active()
}

pub(crate) fn handle_workspace_escape_state(
    chrome: &mut DesktopChromeState,
) -> (bool, Option<BackstageFocusTarget>) {
    if !matches!(
        chrome.active_dialog,
        ActiveDialog::None
            | ActiveDialog::RecoveryPrompt
            | ActiveDialog::UnsavedChangesPrompt
            | ActiveDialog::MarkdownSaveLossPrompt
            | ActiveDialog::OdtSaveLossPrompt
            | ActiveDialog::ExportLossPrompt
    ) {
        chrome.active_dialog = ActiveDialog::None;
        return (true, None);
    }
    if chrome.backstage_open {
        chrome.backstage_open = false;
        chrome.backstage_section = BackstageSection::Overview;
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if chrome.document_library.visible {
        chrome.document_library.visible = false;
        chrome.document_library.selected_paths.clear();
        chrome.document_library.anchor_path = None;
        if chrome.document_library.return_to_start_screen {
            chrome.document_library.return_to_start_screen = false;
            chrome.start_screen.visible = true;
            return (true, Some(BackstageFocusTarget::WorkspaceRoot));
        }
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if chrome.start_screen.visible {
        if chrome.start_screen.selected_category == StartScreenCategory::Settings {
            chrome.start_screen.selected_category = StartScreenCategory::All;
            return (true, Some(BackstageFocusTarget::WorkspaceRoot));
        }
        chrome.start_screen.visible = false;
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if chrome.ribbon_flyout_tab.take().is_some() {
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    (false, None)
}

pub(crate) fn handle_workspace_escape_with_focus(
    state: &mut DocumentWindowState,
    nav_tab: &mut NavigationTabKind,
) -> (bool, Option<BackstageFocusTarget>) {
    let (handled_chrome, focus_target) = handle_workspace_escape_state(&mut state.chrome);
    if handled_chrome {
        return (true, focus_target);
    }
    if state.chrome.image_crop_mode {
        state.chrome.image_crop_mode = false;
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if state.session.format_painter().active {
        if let Ok(cmd_id) = CommandId::new("edit.formatPainterToggle") {
            let _ = state
                .session
                .execute_command(CommandRequest::new(cmd_id, serde_json::json!({})));
        } else {
            *state.session.format_painter_mut() = FormatPainterState::default();
        }
        state.sync_chrome_from_session();
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    state.chrome.sync_from_legacy_active_panel_if_diverged();
    if state.chrome.is_panel_open(ActivePanel::Navigation) && *nav_tab == NavigationTabKind::Find {
        let _ = state.close_panel(ActivePanel::Navigation);
        *nav_tab = NavigationTabKind::Headings;
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if state.session.full_screen() {
        state.session.set_full_screen(false);
        state.sync_chrome_from_session();
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if state.session.view_mode() == DocumentViewMode::PrintPreview {
        let restore_mode = state.chrome.print_preview.close_target_view_mode();
        state.session.set_view_mode(restore_mode);
        state.sync_chrome_from_session();
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    if state.session.view_mode() == DocumentViewMode::ReadMode {
        let restore_mode = state.chrome.pre_read_view_mode;
        state.session.set_view_mode(restore_mode);
        state.sync_chrome_from_session();
        return (true, Some(BackstageFocusTarget::Canvas));
    }
    (false, None)
}

pub(crate) fn classic_menu_dismiss_focus_target(
    chrome: &DesktopChromeState,
    find_has_focus: bool,
    has_window_focus: bool,
) -> Option<BackstageFocusTarget> {
    if chrome.active_dialog != ActiveDialog::None
        || chrome.backstage_open
        || find_has_focus
        || has_window_focus
    {
        return None;
    }
    if !chrome.start_screen.visible && !chrome.document_library.visible {
        Some(BackstageFocusTarget::Canvas)
    } else {
        Some(BackstageFocusTarget::WorkspaceRoot)
    }
}

pub(crate) fn should_activate_classic_f10(chrome: &DesktopChromeState) -> bool {
    chrome.chrome_mode == ChromeMode::ClassicMenus
        && !chrome.backstage_open
        && !chrome.start_screen.visible
        && !chrome.document_library.visible
        && !chrome.full_screen
        && !matches!(
            chrome.view_mode,
            DocumentViewMode::ReadMode | DocumentViewMode::PrintPreview
        )
        && chrome.active_dialog == ActiveDialog::None
}

pub(super) fn single_ascii_letter(key: &str) -> Option<char> {
    let mut chars = key.trim().chars();
    let ch = chars.next()?;
    if chars.next().is_some() || !ch.is_ascii_alphabetic() {
        return None;
    }
    Some(ch.to_ascii_uppercase())
}

pub(crate) fn update_collapsed_flyout_after_keytip(
    chrome: &mut DesktopChromeState,
    keytips: &KeyTipState,
    outcome: &KeyTipStepOutcome,
) {
    if !chrome.ribbon_collapsed {
        return;
    }
    match outcome {
        KeyTipStepOutcome::SelectTab(tab_id) => {
            chrome.ribbon_flyout_tab = (*tab_id != "file").then_some(*tab_id);
        }
        KeyTipStepOutcome::Buffering | KeyTipStepOutcome::NoMatch => {}
        KeyTipStepOutcome::SteppedBack => {
            if keytips.layer == KeyTipLayer::TopBar {
                chrome.ribbon_flyout_tab = None;
            }
        }
        KeyTipStepOutcome::ActivateSlot(_) | KeyTipStepOutcome::Exited => {
            chrome.ribbon_flyout_tab = None;
        }
    }
}

pub(crate) fn resolve_root_workspace_shortcut_slot_with_keymap(
    chrome: &DesktopChromeState,
    keystroke: &gpui_kit::Keystroke,
    platform: KeyPlatform,
    custom: &rocx_commands::CustomKeymap,
) -> Option<&'static str> {
    if chrome.backstage_open
        || chrome.start_screen.visible
        || chrome.document_library.visible
        || chrome.active_dialog != ActiveDialog::None
    {
        return None;
    }
    let slot = match translate_keystroke_with_keymap(keystroke, platform, false, custom) {
        KeyDispatch::Shortcut(req) => match req.command.as_str() {
            "view.toggleFullScreen" => Some("view.fullScreen"),
            "view.printPreview" => Some("view.printPreview"),
            "view.toggleRibbonCollapsed" => Some("view.ribbonCollapsed"),
            "proof.checkDocument" => Some("tools.spelling"),
            "proof.thesaurusLookup" => Some("tools.thesaurus"),
            _ => None,
        },
        KeyDispatch::HostDialog {
            trigger: "ui.openGoTo",
            ..
        } => Some("edit.goTo"),
        KeyDispatch::HostDialog {
            trigger: "ui.openSettings",
            ..
        } => Some("app.settings"),
        _ => None,
    }?;
    chrome
        .feature_visibility
        .is_slot_visible(slot)
        .then_some(slot)
}

pub(super) fn first_descendant_paragraph(
    root: &rocx_store::OoxmlElement,
) -> Option<&rocx_store::OoxmlElement> {
    let mut stack = vec![root];
    while let Some(elem) = stack.pop() {
        if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            return Some(elem);
        }
        for child in elem.children.iter().rev() {
            if let Some(child_elem) = child.as_element() {
                stack.push(child_elem);
            }
        }
    }
    None
}

pub(crate) fn select_outline_row_in_session(session: &mut EditorSession, node_id: NodeId) -> bool {
    let part = session.package().main_part();
    let body_idx = session.store().body().index();
    let target_para = find_element_in_part(part, node_id).and_then(|elem| {
        let para = if elem.kind == NodeKind::Paragraph || elem.is_wml("p") {
            Some(elem)
        } else if elem.kind == NodeKind::Table || elem.is_wml("tbl") {
            first_descendant_paragraph(elem)
        } else if elem.kind == NodeKind::SubDoc || elem.is_wml("subDoc") {
            let mut cur = body_idx.parent_of(elem.id);
            let mut found = None;
            for _ in 0..32 {
                let Some(id) = cur else {
                    break;
                };
                if let Some(anc) = find_element_in_part(part, id)
                    && (anc.kind == NodeKind::Paragraph || anc.is_wml("p"))
                {
                    found = Some(anc);
                    break;
                }
                cur = body_idx.parent_of(id);
            }
            found
        } else {
            None
        }?;
        Some((
            para.id,
            project_final_paragraph_text(para).encode_utf16().count(),
        ))
    });
    let Some((para_id, utf16_len)) = target_para else {
        return false;
    };
    let part_id = session.package().main_part_id().clone();
    let pos = CaretPosition {
        part_id,
        paragraph_id: para_id,
        utf16_offset: u32::try_from(utf16_len).unwrap_or(0),
    };
    session
        .set_selection(DocumentSelection::collapsed(StoryScope::Body, pos))
        .is_ok()
}

pub(crate) fn can_open_import_styles_picker(state: &mut DocumentWindowState) -> bool {
    let st = HostChromeRouter::import_styles_state(&state.session);
    if !st.enabled {
        state
            .chrome
            .set_status_banner(crate::state::StatusBannerKind::Warning, st.disabled_reason);
        return false;
    }
    true
}

pub(crate) fn should_scroll_after_navigation_slot(slot_id: &str) -> bool {
    matches!(
        slot_id,
        "comment.next"
            | "comment.prev"
            | "review.next_change"
            | "review.prev_change"
            | "review.accept_next"
            | "review.reject_next"
            | "form.nextField"
            | "form.prevField"
    )
}

pub(crate) fn apply_chrome_activation_outcome(
    state: &mut DocumentWindowState,
    slot_id: &str,
    res: &ChromeActivationResult,
) -> bool {
    match res {
        ChromeActivationResult::Executed { changed, .. } => {
            if slot_id != "form.validateAll" {
                state.chrome.clear_status_banner();
            }
            if slot_id == "file.updateAttachedTemplate" {
                state.template_update = TemplateUpdateOutcome::NoAttachedTemplate;
                state.dismissed_banners.template_consent = true;
                return true;
            }
            *changed && state.session.cached_layout().is_none()
        }
        ChromeActivationResult::Error { message, .. } => {
            state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Error, message.clone());
            false
        }
        ChromeActivationResult::Disabled {
            reason, reason_key, ..
        } => {
            let msg = if reason.is_empty() {
                catalog(state.session.locale()).translate(reason_key)
            } else {
                reason.clone()
            };
            state
                .chrome
                .set_status_banner(crate::state::StatusBannerKind::Warning, msg);
            false
        }
        ChromeActivationResult::DialogOpened { .. }
        | ChromeActivationResult::HostViewToggled { .. } => {
            state.chrome.clear_status_banner();
            false
        }
        ChromeActivationResult::HostActionRequested { .. } => false,
    }
}

pub(crate) fn apply_comment_slot_activation(
    state: &mut DocumentWindowState,
    slot_id: &str,
    res: &ChromeActivationResult,
    focus_comment_composer: &mut bool,
    focus_comment_thread: &mut bool,
) -> bool {
    let should_invalidate = apply_chrome_activation_outcome(state, slot_id, res);
    if slot_id == "comment.new"
        && matches!(
            res,
            ChromeActivationResult::HostViewToggled { active: true, .. }
        )
    {
        *focus_comment_composer = true;
        *focus_comment_thread = false;
    } else if !state.chrome.is_panel_open(ActivePanel::Comments) {
        *focus_comment_composer = false;
        *focus_comment_thread = false;
    }
    should_invalidate
}

#[must_use]
pub(super) fn navigation_pane_inner_width_px(
    layout: &PaneDockLayout,
    viewport_size: (f32, f32),
) -> f32 {
    let (left_w, right_w) = layout.effective_widths(viewport_size.0);
    if layout.left == ActivePanel::Navigation {
        (left_w.clamp(MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX) - 1.0).max(0.0)
    } else if layout.right == ActivePanel::Navigation {
        (right_w.clamp(MIN_PANE_WIDTH_PX, MAX_PANE_WIDTH_PX) - 1.0).max(0.0)
    } else if let Some(det) = layout.detached
        && det.panel == ActivePanel::Navigation
    {
        (det.bounds.clamp_to_viewport(viewport_size).width_px - 2.0).max(0.0)
    } else {
        (DEFAULT_PANE_WIDTH_PX - 1.0).max(0.0)
    }
}

#[must_use]
pub(super) fn thumbnail_overscan_rows_for_columns(columns: usize) -> usize {
    THUMBNAIL_OVERSCAN_ROWS.div_ceil(columns.max(1))
}

pub(super) fn thumbnail_raster_geometry(page: &PageLayout) -> (f64, u32, u32) {
    let max_w = f64::from(THUMBNAIL_MAX_PREVIEW_WIDTH_PX);
    let max_h = f64::from(THUMBNAIL_MAX_PREVIEW_HEIGHT_PX);
    let w_pt = page.width_pt.max(1.0);
    let h_pt = page.height_pt.max(1.0);
    let scale = (max_w / w_pt).min(max_h / h_pt).clamp(0.05, 1.0);
    let width_px = (w_pt * scale).round().clamp(16.0, max_w) as u32;
    let height_px = (h_pt * scale).round().clamp(16.0, max_h) as u32;
    (scale, width_px, height_px)
}

pub(super) fn plan_missing_thumbnails(
    visible_range: Range<usize>,
    page_hashes: &[u64],
    thumb_cache: &ThumbnailCache,
    show_formatting_marks: bool,
) -> Vec<ThumbnailRasterPlan> {
    let mut planned = Vec::new();
    for page_index in visible_range {
        let Some(&list_hash) = page_hashes.get(page_index) else {
            continue;
        };
        if list_hash == 0 {
            continue;
        }
        let key = ThumbnailKey::new(page_index, list_hash, show_formatting_marks);
        if thumb_cache.contains(&key) || thumb_cache.is_in_flight(&key) {
            continue;
        }
        planned.push(ThumbnailRasterPlan {
            page_index,
            list_hash,
        });
    }
    planned
}

pub(super) fn build_thumbnail_items_with_hashes(
    layout: &DocumentLayout,
    visible_range: Range<usize>,
    page_hashes: &[u64],
    thumb_cache: &ThumbnailCache,
    show_formatting_marks: bool,
) -> Vec<PageThumbnailItem> {
    let clamped_start = visible_range.start.min(layout.pages.len());
    let clamped_end = visible_range.end.clamp(clamped_start, layout.pages.len());
    (clamped_start..clamped_end)
        .filter_map(|page_index| {
            let page = layout.pages.get(page_index)?;
            let (_, width_px, height_px) = thumbnail_raster_geometry(page);
            let list_hash = page_hashes.get(page_index).copied();
            let image = list_hash
                .and_then(|hash| {
                    let key = ThumbnailKey::new(page_index, hash, show_formatting_marks);
                    thumb_cache.peek_or_stale(&key)
                })
                .or_else(|| thumb_cache.peek_latest_for_page(page_index));
            Some(PageThumbnailItem {
                page_index,
                display_label: page.formatted_page_number.to_string(),
                width_px,
                height_px,
                image,
            })
        })
        .collect()
}

/// Computes a clamped scroll offset along one axis so `[item_start, item_end]` sits inside `margin`.
pub(crate) fn reveal_axis_offset(
    view_start: f64,
    view_len: f64,
    item_start: f64,
    item_end: f64,
    margin: f64,
    max_start: f64,
) -> Option<f64> {
    if view_len <= 1.0 {
        return None;
    }
    let raw_target = if item_start < view_start + margin {
        item_start - margin
    } else if item_end > view_start + view_len - margin {
        item_end + margin - view_len
    } else {
        return None;
    };
    let clamped = raw_target.clamp(0.0, max_start.max(0.0));
    ((clamped - view_start).abs() >= 0.5).then_some(clamped)
}

/// Computes the clamped vertical scroll offset for a viewport-relative `PageUp` or `PageDown` step.
pub(crate) fn page_scroll_offset(
    current: f64,
    viewport_len: f64,
    direction: PageDirection,
    max_start: f64,
) -> f64 {
    let step = (viewport_len * 0.9).max(1.0);
    let target = match direction {
        PageDirection::Down => current + step,
        PageDirection::Up => current - step,
    };
    target.clamp(0.0, max_start.max(0.0))
}

/// Requests orderly close-guard evaluation across every open desktop window before quitting.
pub fn request_close_all_windows_or_quit(cx: &mut App) {
    let windows = cx.windows();
    if windows.is_empty() {
        cx.quit();
        return;
    }
    for handle in windows {
        if let Some(ws_win) = handle.downcast::<AppWorkspaceView>() {
            let _ = ws_win.update(cx, |view, window, cx| {
                if view.state.request_window_close() {
                    window.remove_window();
                } else {
                    view.sync_active_dialog_to_window(window, cx);
                    cx.notify();
                }
            });
        } else {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
}
