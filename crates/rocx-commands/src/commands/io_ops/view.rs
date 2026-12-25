use super::{
    CanExecuteState, ChromeMode, CommandError, DocumentProtectionEdit, DocumentViewMode,
    EditorMode, EditorSession, IoError, MAX_ZOOM, MIN_OPTIMAL_CONTENT_WIDTH_PT, MIN_ZOOM,
    MarkupViewMode, OoxmlPackage, PageSpreadMode, Path, PrintPreviewGrid, SplitViewMode,
    StoreRejection, StoryScope, TemplateUpdateOutcome, TextDirection, TrackedAuthoringEngine,
    UiThemePreference, VIEWPORT_FIT_PADDING_PT, Value, WordCountMethod,
    apply_attached_template_on_open,
    enabled_state, inspect_attached_template, json, localized_disabled, localized_reason,
    obj_or_empty, opt_bool, opt_f64, opt_str, read_document_protection, read_tracking_settings,
    reject_unknown_keys, req_f64, req_str,
};

pub(super) fn apply_attached_template_opt(
    package: &mut OoxmlPackage,
    trusted_dir: Option<&Path>,
    limits: &rocx_contracts::ResourceLimits,
) -> Result<TemplateUpdateOutcome, CommandError> {
    // An empty non-absolute path never satisfies `AllowAutoUpdate` in
    // `classify_attached_template_target` and prevents any disk read when
    // `templatesDir` is omitted (`confirm = false`).
    let dir = trusted_dir.unwrap_or_else(|| Path::new(""));
    apply_attached_template_on_open(package, dir, limits, false)
        .map_err(|e| CommandError::Io(IoError::Store(e)))
}

pub(super) fn inspect_attached_template_opt(
    package: &OoxmlPackage,
    trusted_dir: Option<&Path>,
) -> Option<rocx_store::AttachedTemplateStatus> {
    let dir = trusted_dir.unwrap_or_else(|| Path::new(""));
    inspect_attached_template(package, dir)
}

pub(super) fn exec_view_chrome_mode(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let mode = match req_str(map, "mode")? {
        "modern" | "modernRibbon" | "ribbon" => ChromeMode::ModernRibbon,
        "classic" | "classicMenus" | "menus" => ChromeMode::ClassicMenus,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported chrome mode `{other}`"
            )));
        }
    };
    let prev = session.chrome_mode();
    session.set_chrome_mode(mode);
    Ok((prev != mode, json!({})))
}

pub(super) fn exec_view_direction(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let next = match opt_str(map, "direction")? {
        None | Some("auto") => None,
        Some("ltr") | Some("Ltr") => Some(TextDirection::Ltr),
        Some("rtl") | Some("Rtl") => Some(TextDirection::Rtl),
        Some(other) => {
            return Err(CommandError::BadRequest(format!(
                "unsupported direction `{other}`"
            )));
        }
    };
    let prev = session.direction();
    session.set_direction_override(next);
    Ok((
        true,
        json!({ "previous": format!("{prev:?}"), "current": format!("{:?}", session.direction()) }),
    ))
}

pub(super) fn exec_view_zoom_in(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let step = opt_f64(map, "step")?.unwrap_or(0.10);
    if !step.is_finite() || step <= 0.0 {
        return Err(CommandError::BadRequest(
            "zoom step must be positive".to_owned(),
        ));
    }
    let next = (session.zoom() + step).clamp(MIN_ZOOM, MAX_ZOOM);
    let changed = (next - session.zoom()).abs() > f64::EPSILON;
    session.set_zoom(next)?;
    Ok((changed, json!({ "zoom": next })))
}

pub(super) fn exec_view_zoom_out(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let step = opt_f64(map, "step")?.unwrap_or(0.10);
    if !step.is_finite() || step <= 0.0 {
        return Err(CommandError::BadRequest(
            "zoom step must be positive".to_owned(),
        ));
    }
    let next = (session.zoom() - step).clamp(MIN_ZOOM, MAX_ZOOM);
    let changed = (next - session.zoom()).abs() > f64::EPSILON;
    session.set_zoom(next)?;
    Ok((changed, json!({ "zoom": next })))
}

pub(super) fn exec_view_set_zoom(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let zoom = req_f64(map, "zoom")?;
    let prev = session.zoom();
    session.set_zoom(zoom)?;
    let actual = session.zoom();
    let changed = (actual - prev).abs() > f64::EPSILON;
    Ok((changed, json!({ "zoom": actual })))
}

pub(super) fn require_positive_viewport_dim(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<f64, CommandError> {
    let val = req_f64(map, key)?;
    if !val.is_finite() || val <= 0.0 {
        return Err(CommandError::BadRequest(format!(
            "{key} must be a finite positive number"
        )));
    }
    Ok(val)
}

pub(super) fn active_page_metrics(
    session: &mut EditorSession,
) -> Result<(f64, f64, f64), CommandError> {
    let focus = session.selection().focus();
    let layout = session.ensure_layout()?;
    let page_idx = rocx_layout::caret_at(layout, &focus).map_or(0, |c| c.page_index);
    let page = layout
        .pages
        .get(page_idx)
        .or_else(|| layout.pages.first())
        .ok_or_else(|| CommandError::BadRequest("document has no laid-out pages".to_owned()))?;
    if !page.width_pt.is_finite()
        || page.width_pt <= 0.0
        || !page.height_pt.is_finite()
        || page.height_pt <= 0.0
    {
        return Err(CommandError::BadRequest(
            "active page has invalid dimensions".to_owned(),
        ));
    }
    let raw_content_w = page.content_rect.width();
    let content_w = if raw_content_w.is_finite() {
        raw_content_w.max(MIN_OPTIMAL_CONTENT_WIDTH_PT)
    } else {
        MIN_OPTIMAL_CONTENT_WIDTH_PT
    };
    Ok((page.width_pt, page.height_pt, content_w))
}

pub(super) fn apply_computed_zoom(
    session: &mut EditorSession,
    raw_zoom: f64,
) -> Result<(bool, Value), CommandError> {
    if !raw_zoom.is_finite() {
        return Err(CommandError::BadRequest(
            "computed zoom must be finite".to_owned(),
        ));
    }
    let clamped = raw_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    let prev = session.zoom();
    session.set_zoom(clamped)?;
    let actual = session.zoom();
    let changed = (actual - prev).abs() > f64::EPSILON;
    Ok((changed, json!({ "zoom": actual })))
}

pub(super) fn exec_view_zoom_fit_width(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let viewport_w = require_positive_viewport_dim(map, "viewportWidthPt")?;
    let (page_w, _, _) = active_page_metrics(session)?;
    apply_computed_zoom(session, viewport_w / (page_w + VIEWPORT_FIT_PADDING_PT))
}

pub(super) fn exec_view_zoom_fit_page(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let viewport_w = require_positive_viewport_dim(map, "viewportWidthPt")?;
    let viewport_h = require_positive_viewport_dim(map, "viewportHeightPt")?;
    let (page_w, page_h, _) = active_page_metrics(session)?;
    let w_factor = viewport_w / (page_w + VIEWPORT_FIT_PADDING_PT);
    let h_factor = viewport_h / (page_h + VIEWPORT_FIT_PADDING_PT);
    apply_computed_zoom(session, w_factor.min(h_factor))
}

pub(super) fn exec_view_zoom_optimal(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let viewport_w = require_positive_viewport_dim(map, "viewportWidthPt")?;
    let (_, _, content_w) = active_page_metrics(session)?;
    apply_computed_zoom(session, (viewport_w - VIEWPORT_FIT_PADDING_PT) / content_w)
}

pub(super) fn can_hide_whitespace(session: &EditorSession) -> bool {
    session.view_mode() == DocumentViewMode::PrintLayout
        && session.page_spread_mode() == PageSpreadMode::SinglePage
}

pub(super) fn can_toggle_hide_whitespace(session: &EditorSession) -> CanExecuteState {
    if can_hide_whitespace(session) {
        enabled_state(session.hide_whitespace())
    } else {
        localized_disabled(session, "disabledReason.hideWhitespacePrintSingleOnly")
    }
}

pub(super) fn can_toggle_full_screen(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.full_screen())
}

pub(super) fn can_toggle_split_view(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.split_view_mode() == SplitViewMode::TopBottom)
}

pub(super) fn can_toggle_split_side_by_side(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.split_view_mode() == SplitViewMode::SideBySide)
}

pub(super) fn can_view_print_preview(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.view_mode() == DocumentViewMode::PrintPreview)
}

pub(super) fn can_toggle_dark_canvas(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.dark_canvas())
}

pub(super) fn can_toggle_gridlines(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.show_gridlines())
}

pub(super) fn can_toggle_snap_to_grid(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.snap_to_grid())
}

pub(super) fn can_toggle_baseline_grid(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.show_baseline_grid())
}

pub(super) fn can_toggle_boundaries(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.show_boundaries())
}

pub(super) const fn view_mode_str(mode: DocumentViewMode) -> &'static str {
    match mode {
        DocumentViewMode::PrintLayout => "printLayout",
        DocumentViewMode::WebLayout => "webLayout",
        DocumentViewMode::Draft => "draft",
        DocumentViewMode::Outline => "outline",
        DocumentViewMode::ReadMode => "readMode",
        DocumentViewMode::PrintPreview => "printPreview",
    }
}

pub(super) fn parse_view_mode(raw: &str) -> Result<DocumentViewMode, CommandError> {
    match raw {
        "printLayout" | "PrintLayout" | "print_layout" => Ok(DocumentViewMode::PrintLayout),
        "webLayout" | "WebLayout" | "web_layout" => Ok(DocumentViewMode::WebLayout),
        "draft" | "Draft" | "draftView" | "draft_view" => Ok(DocumentViewMode::Draft),
        "outline" | "Outline" | "outlineView" | "outline_view" => Ok(DocumentViewMode::Outline),
        "readMode" | "ReadMode" | "read_mode" => Ok(DocumentViewMode::ReadMode),
        "printPreview" | "PrintPreview" | "print_preview" => Ok(DocumentViewMode::PrintPreview),
        other => Err(CommandError::BadRequest(format!(
            "unsupported view mode `{other}`"
        ))),
    }
}

pub(super) const fn page_spread_str(mode: PageSpreadMode) -> &'static str {
    match mode {
        PageSpreadMode::SinglePage => "singlePage",
        PageSpreadMode::MultiPage => "multiPage",
        PageSpreadMode::BookView => "bookView",
    }
}

pub(super) fn parse_page_spread(raw: &str) -> Result<PageSpreadMode, CommandError> {
    match raw {
        "singlePage" | "SinglePage" | "single_page" | "single" => Ok(PageSpreadMode::SinglePage),
        "multiPage" | "MultiPage" | "multi_page" | "multi" => Ok(PageSpreadMode::MultiPage),
        "bookView" | "BookView" | "book_view" | "book" => Ok(PageSpreadMode::BookView),
        other => Err(CommandError::BadRequest(format!(
            "unsupported page spread mode `{other}`"
        ))),
    }
}

pub(super) const fn print_preview_grid_str(grid: PrintPreviewGrid) -> &'static str {
    match grid {
        PrintPreviewGrid::Single => "single",
        PrintPreviewGrid::TwoUp => "twoUp",
        PrintPreviewGrid::FourUp => "fourUp",
        PrintPreviewGrid::SixUp => "sixUp",
        PrintPreviewGrid::BookSpread => "bookSpread",
    }
}

pub(super) fn parse_print_preview_grid(raw: &str) -> Result<PrintPreviewGrid, CommandError> {
    match raw {
        "single" | "Single" | "1up" | "oneUp" => Ok(PrintPreviewGrid::Single),
        "twoUp" | "TwoUp" | "two_up" | "2up" => Ok(PrintPreviewGrid::TwoUp),
        "fourUp" | "FourUp" | "four_up" | "4up" => Ok(PrintPreviewGrid::FourUp),
        "sixUp" | "SixUp" | "six_up" | "6up" => Ok(PrintPreviewGrid::SixUp),
        "bookSpread" | "BookSpread" | "book_spread" | "book" => Ok(PrintPreviewGrid::BookSpread),
        other => Err(CommandError::BadRequest(format!(
            "unsupported print preview grid `{other}`"
        ))),
    }
}

pub(super) fn exec_view_set_view_mode(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["mode"])?;
    let next = parse_view_mode(req_str(map, "mode")?)?;
    let prev = session.view_mode();
    session.set_view_mode(next);
    Ok((prev != next, json!({ "mode": view_mode_str(next) })))
}

pub(super) fn parse_editor_mode(raw: &str) -> Result<EditorMode, CommandError> {
    EditorMode::parse_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unsupported editor mode `{raw}`")))
}

pub(super) fn set_session_track_revisions(
    session: &mut EditorSession,
    enabled: bool,
) -> Result<(), CommandError> {
    let mark = Some(session.final_selection_mark());
    session.with_atomic_package_undo(StoryScope::Body, mark, |store| {
        TrackedAuthoringEngine::set_track_revisions(store, enabled)?;
        Ok(((), None))
    })
}

pub(super) fn enter_reviewing_mode(
    session: &mut EditorSession,
    prot_edit: DocumentProtectionEdit,
    enforced: bool,
) -> Result<(), CommandError> {
    if enforced
        && matches!(
            prot_edit,
            DocumentProtectionEdit::ReadOnly
                | DocumentProtectionEdit::Comments
                | DocumentProtectionEdit::Forms
        )
    {
        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
    }
    session.set_viewing_mode(false);
    if !session.is_tracked_authoring() {
        set_session_track_revisions(session, true)?;
    }
    if matches!(
        session.markup_mode(),
        MarkupViewMode::NoMarkup | MarkupViewMode::Original
    ) {
        session.set_markup_mode(MarkupViewMode::SimpleMarkup);
    }
    if session.view_mode() == DocumentViewMode::ReadMode {
        session.set_view_mode(DocumentViewMode::PrintLayout);
    }
    Ok(())
}

pub(super) fn enter_editing_mode(
    session: &mut EditorSession,
    prot_edit: DocumentProtectionEdit,
    enforced: bool,
) -> Result<(), CommandError> {
    if enforced {
        match prot_edit {
            DocumentProtectionEdit::TrackedChanges => {
                return Err(CommandError::Rejected(
                    StoreRejection::TrackedChangesUnsupported,
                ));
            }
            DocumentProtectionEdit::ReadOnly
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::Forms => {
                return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
            }
            DocumentProtectionEdit::None => {}
        }
    }
    session.set_viewing_mode(false);
    if read_tracking_settings(session.package()).track_revisions {
        set_session_track_revisions(session, false)?;
    }
    if session.view_mode() == DocumentViewMode::ReadMode {
        session.set_view_mode(DocumentViewMode::PrintLayout);
    }
    Ok(())
}

pub(super) fn exec_view_set_editor_mode(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["mode"])?;
    let target = parse_editor_mode(req_str(map, "mode")?)?;
    let prev = session.editor_mode();
    let prot = read_document_protection(session.package());

    match target {
        EditorMode::Viewing => session.set_viewing_mode(true),
        EditorMode::Reviewing => enter_reviewing_mode(session, prot.edit, prot.enforced)?,
        EditorMode::Editing => enter_editing_mode(session, prot.edit, prot.enforced)?,
    }

    let current = session.editor_mode();
    Ok((
        prev != current,
        json!({
            "mode": current.as_str(),
            "editorMode": current.as_str(),
            "trackRevisions": session.is_tracked_authoring(),
        }),
    ))
}

pub(super) fn exec_view_set_page_spread(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["spread", "mode"])?;
    let raw = match (opt_str(map, "spread")?, opt_str(map, "mode")?) {
        (Some(s), None) | (None, Some(s)) => s,
        (Some(s), Some(m)) if s == m => s,
        (Some(_), Some(_)) => {
            return Err(CommandError::BadRequest(
                "conflicting `spread` and `mode` values".to_owned(),
            ));
        }
        (None, None) => {
            return Err(CommandError::BadRequest(
                "missing required string `spread`".to_owned(),
            ));
        }
    };
    let next = parse_page_spread(raw)?;
    let prev = session.page_spread_mode();
    session.set_page_spread_mode(next);
    Ok((prev != next, json!({ "spread": page_spread_str(next) })))
}

pub(super) fn exec_view_toggle_hide_whitespace(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    if !can_hide_whitespace(session) {
        return Err(CommandError::BadRequest(localized_reason(
            session,
            "disabledReason.hideWhitespacePrintSingleOnly",
        )));
    }
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["hide", "value", "enabled"])?;
    let prev = session.hide_whitespace();
    let explicit = opt_bool(map, "hide")?
        .or(opt_bool(map, "value")?)
        .or(opt_bool(map, "enabled")?);
    let next = explicit.unwrap_or(!prev);
    session.set_hide_whitespace(next);
    Ok((prev != next, json!({ "hideWhitespace": next })))
}

pub(super) fn exec_view_toggle_full_screen(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["fullScreen", "active", "value", "enabled"])?;
    let prev = session.full_screen();
    let explicit = opt_bool(map, "fullScreen")?
        .or(opt_bool(map, "active")?)
        .or(opt_bool(map, "value")?)
        .or(opt_bool(map, "enabled")?);
    let next = explicit.unwrap_or(!prev);
    session.set_full_screen(next);
    Ok((prev != next, json!({ "fullScreen": next })))
}

pub(super) fn parse_split_toggle_param(params: &Value) -> Result<Option<bool>, CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["split", "active", "value", "enabled"])?;
    Ok(opt_bool(map, "split")?
        .or(opt_bool(map, "active")?)
        .or(opt_bool(map, "value")?)
        .or(opt_bool(map, "enabled")?))
}

pub(super) fn exec_view_toggle_split_view(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let explicit = parse_split_toggle_param(params)?;
    let prev_mode = session.split_view_mode();
    let next_mode = match explicit {
        Some(true) => SplitViewMode::TopBottom,
        Some(false) => SplitViewMode::None,
        None => {
            if prev_mode == SplitViewMode::TopBottom {
                SplitViewMode::None
            } else {
                SplitViewMode::TopBottom
            }
        }
    };
    session.set_split_view_mode(next_mode);
    Ok((
        prev_mode != next_mode,
        json!({
            "splitView": session.split_view(),
            "splitMode": next_mode.as_str(),
            "ratio": session.split_view_ratio(),
        }),
    ))
}

pub(super) fn exec_view_toggle_split_side_by_side(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let explicit = parse_split_toggle_param(params)?;
    let prev_mode = session.split_view_mode();
    let next_mode = match explicit {
        Some(true) => SplitViewMode::SideBySide,
        Some(false) => {
            if prev_mode == SplitViewMode::SideBySide {
                SplitViewMode::None
            } else {
                prev_mode
            }
        }
        None => {
            if prev_mode == SplitViewMode::SideBySide {
                SplitViewMode::None
            } else {
                SplitViewMode::SideBySide
            }
        }
    };
    session.set_split_view_mode(next_mode);
    Ok((
        prev_mode != next_mode,
        json!({
            "splitSideBySide": next_mode == SplitViewMode::SideBySide,
            "splitView": session.split_view(),
            "splitMode": next_mode.as_str(),
            "ratio": session.split_view_ratio(),
        }),
    ))
}

pub(super) fn exec_view_set_split_ratio(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["ratio", "value"])?;
    let raw = match (opt_f64(map, "ratio")?, opt_f64(map, "value")?) {
        (Some(r), None) | (None, Some(r)) => r,
        (Some(r), Some(v)) if (r - v).abs() <= f64::EPSILON => r,
        (Some(_), Some(_)) => {
            return Err(CommandError::BadRequest(
                "conflicting `ratio` and `value` parameters".to_owned(),
            ));
        }
        (None, None) => {
            return Err(CommandError::BadRequest(
                "missing required number `ratio`".to_owned(),
            ));
        }
    };
    let prev = session.split_view_ratio();
    let clamped = session.set_split_view_ratio(raw)?;
    let changed = (clamped - prev).abs() > f64::EPSILON;
    Ok((changed, json!({ "ratio": clamped })))
}

pub(super) fn exec_view_set_print_preview_grid(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["grid", "mode"])?;
    let raw = match (opt_str(map, "grid")?, opt_str(map, "mode")?) {
        (Some(g), None) | (None, Some(g)) => g,
        (Some(g), Some(m)) if g == m => g,
        (Some(_), Some(_)) => {
            return Err(CommandError::BadRequest(
                "conflicting `grid` and `mode` values".to_owned(),
            ));
        }
        (None, None) => {
            return Err(CommandError::BadRequest(
                "missing required string `grid`".to_owned(),
            ));
        }
    };
    let next = parse_print_preview_grid(raw)?;
    let prev = session.print_preview_grid();
    session.set_print_preview_grid(next);
    Ok((
        prev != next,
        json!({ "grid": print_preview_grid_str(next) }),
    ))
}

pub(super) fn exec_view_print_preview(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let prev = session.view_mode();
    session.set_view_mode(DocumentViewMode::PrintPreview);
    Ok((
        prev != DocumentViewMode::PrintPreview,
        json!({ "mode": view_mode_str(DocumentViewMode::PrintPreview) }),
    ))
}

pub(super) const fn ui_theme_str(pref: UiThemePreference) -> &'static str {
    match pref {
        UiThemePreference::System => "system",
        UiThemePreference::Light => "light",
        UiThemePreference::Dark => "dark",
        UiThemePreference::HighContrastDark => "highContrastDark",
    }
}

pub(super) fn parse_ui_theme(raw: &str) -> Result<UiThemePreference, CommandError> {
    match raw {
        "system" | "System" => Ok(UiThemePreference::System),
        "light" | "Light" => Ok(UiThemePreference::Light),
        "dark" | "Dark" => Ok(UiThemePreference::Dark),
        "highContrastDark" | "HighContrastDark" | "high_contrast_dark" | "highContrast" => {
            Ok(UiThemePreference::HighContrastDark)
        }
        other => Err(CommandError::BadRequest(format!(
            "unsupported UI theme `{other}`"
        ))),
    }
}

pub(super) fn exec_view_set_theme(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["theme", "preference", "mode"])?;
    let mut chosen: Option<UiThemePreference> = None;
    for key in ["theme", "preference", "mode"] {
        if let Some(raw) = opt_str(map, key)? {
            let parsed = parse_ui_theme(raw)?;
            if let Some(prev_choice) = chosen
                && prev_choice != parsed
            {
                return Err(CommandError::BadRequest(
                    "conflicting `theme`, `preference`, and `mode` values".to_owned(),
                ));
            }
            chosen = Some(parsed);
        }
    }
    let next = chosen
        .ok_or_else(|| CommandError::BadRequest("missing required string `theme`".to_owned()))?;
    let prev = session.ui_theme_preference();
    session.set_ui_theme_preference(next);
    Ok((prev != next, json!({ "theme": ui_theme_str(next) })))
}

pub(super) fn exec_view_set_word_count_method(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["method"])?;
    let raw = req_str(map, "method")?;
    let next = WordCountMethod::parse_str(raw).ok_or_else(|| {
        CommandError::BadRequest(format!("unsupported word count method `{raw}`"))
    })?;
    let prev = session.word_count_method();
    session.set_word_count_method(next);
    Ok((prev != next, json!({ "method": next.as_str() })))
}
