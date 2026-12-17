use super::{
    CanExecuteState, CommandError, DocumentCoreProperties, DocumentCustomProperty,
    DocumentProtectionEdit, EditorSession, FormatId, GridConfig, LifecycleOp, Path, PathBuf,
    PathSandbox, StoryScope, TemplateUpdateOutcome, TemplatesConfig, TransactionOptions, TreeDocOp,
    UiScale, Value, enabled_state, json, localized_disabled, obj_or_empty, opt_bool, opt_f64,
    opt_str, parse_double_opt_str, read_core_properties, read_custom_properties,
    read_document_protection, read_first_section_page_number_start, reject_unknown_keys, req_f64,
    resolve_read_dir_str, validate_custom_properties_list, write_atomic_bytes,
};

pub(super) fn exec_toggle_visual_aid(
    session: &mut EditorSession,
    params: &Value,
    primary_key: &str,
    out_key: &str,
    get: fn(&EditorSession) -> bool,
    set: fn(&mut EditorSession, bool),
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[primary_key, "active", "value", "enabled"])?;
    let prev = get(session);
    let explicit = opt_bool(map, primary_key)?
        .or(opt_bool(map, "active")?)
        .or(opt_bool(map, "value")?)
        .or(opt_bool(map, "enabled")?);
    let next = explicit.unwrap_or(!prev);
    set(session, next);
    Ok((prev != next, json!({ out_key: next })))
}

pub(super) fn exec_view_toggle_dark_canvas(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "darkCanvas",
        "darkCanvas",
        EditorSession::dark_canvas,
        EditorSession::set_dark_canvas,
    )
}

pub(super) fn exec_view_toggle_gridlines(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "showGridlines",
        "showGridlines",
        EditorSession::show_gridlines,
        EditorSession::set_show_gridlines,
    )
}

pub(super) fn exec_view_toggle_snap_to_grid(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "snapToGrid",
        "snapToGrid",
        EditorSession::snap_to_grid,
        EditorSession::set_snap_to_grid,
    )
}

pub(super) fn exec_view_toggle_baseline_grid(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "showBaselineGrid",
        "showBaselineGrid",
        EditorSession::show_baseline_grid,
        EditorSession::set_show_baseline_grid,
    )
}

pub(super) fn exec_view_toggle_boundaries(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "showBoundaries",
        "showBoundaries",
        EditorSession::show_boundaries,
        EditorSession::set_show_boundaries,
    )
}

pub(super) fn parse_grid_pt_param(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<f32>, CommandError> {
    if !map.contains_key(key) {
        return Ok(None);
    }
    let raw = req_f64(map, key)?;
    let min = f64::from(GridConfig::MIN_SPACING_PT);
    let max = f64::from(GridConfig::MAX_SPACING_PT);
    if !raw.is_finite() || !(min..=max).contains(&raw) {
        return Err(CommandError::BadRequest(format!(
            "`{key}` ({raw}) must be finite in {min}..={max}"
        )));
    }
    #[allow(clippy::cast_possible_truncation)]
    Ok(Some(raw as f32))
}

pub(super) fn exec_view_set_grid_config(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["gridSpacingPt", "baselineStepPt"])?;
    let next_grid = parse_grid_pt_param(map, "gridSpacingPt")?;
    let next_base = parse_grid_pt_param(map, "baselineStepPt")?;
    if next_grid.is_none() && next_base.is_none() {
        return Err(CommandError::BadRequest(
            "expected `gridSpacingPt` or `baselineStepPt`".to_owned(),
        ));
    }
    let prev = session.grid_config();
    let candidate = GridConfig {
        grid_spacing_pt: next_grid.unwrap_or(prev.grid_spacing_pt),
        baseline_step_pt: next_base.unwrap_or(prev.baseline_step_pt),
    };
    let updated = session.set_grid_config(candidate)?;
    Ok((
        prev != updated,
        json!({
            "gridSpacingPt": updated.grid_spacing_pt,
            "baselineStepPt": updated.baseline_step_pt,
        }),
    ))
}

pub(super) fn can_toggle_style_spotlight(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.show_style_spotlight())
}

pub(super) fn can_toggle_language_tags(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.show_language_tags())
}

pub(super) fn can_toggle_ribbon_collapsed(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.ribbon_collapsed())
}

pub(super) fn can_set_properties(session: &EditorSession) -> CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced
        && matches!(
            prot.edit,
            DocumentProtectionEdit::ReadOnly
                | DocumentProtectionEdit::Comments
                | DocumentProtectionEdit::Forms
        )
    {
        return localized_disabled(session, "disabledReason.viewing");
    }
    enabled_state(false)
}

pub(super) fn exec_view_set_ui_scale(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["scale", "uiScale", "factor", "value"])?;
    let mut chosen: Option<f64> = None;
    for key in ["scale", "uiScale", "factor", "value"] {
        if let Some(raw) = opt_f64(map, key)? {
            if let Some(prev_val) = chosen
                && (prev_val - raw).abs() > f64::EPSILON
            {
                return Err(CommandError::BadRequest(
                    "conflicting `scale`, `uiScale`, `factor`, and `value` values".to_owned(),
                ));
            }
            chosen = Some(raw);
        }
    }
    let raw = chosen
        .ok_or_else(|| CommandError::BadRequest("missing required number `scale`".to_owned()))?;
    if !raw.is_finite() {
        return Err(CommandError::BadRequest(format!(
            "UI scale ({raw}) must be finite in {}..={}",
            UiScale::MIN,
            UiScale::MAX
        )));
    }
    #[allow(clippy::cast_possible_truncation)]
    let candidate =
        UiScale::new(raw as f32).map_err(|e| CommandError::BadRequest(e.to_string()))?;
    let prev = session.ui_scale();
    let updated = session.set_ui_scale(candidate)?;
    Ok((
        (prev.factor() - updated.factor()).abs() > f32::EPSILON,
        json!({ "scale": updated.factor(), "uiScale": updated.factor() }),
    ))
}

pub(super) fn exec_view_toggle_style_spotlight(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "showStyleSpotlight",
        "showStyleSpotlight",
        EditorSession::show_style_spotlight,
        EditorSession::set_show_style_spotlight,
    )
}

pub(super) fn exec_view_toggle_language_tags(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "showLanguageTags",
        "showLanguageTags",
        EditorSession::show_language_tags,
        EditorSession::set_show_language_tags,
    )
}

pub(super) fn exec_view_toggle_ribbon_collapsed(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["collapsed", "ribbonCollapsed", "active", "value", "enabled"],
    )?;
    let prev = session.ribbon_collapsed();
    let explicit = opt_bool(map, "collapsed")?
        .or(opt_bool(map, "ribbonCollapsed")?)
        .or(opt_bool(map, "active")?)
        .or(opt_bool(map, "value")?)
        .or(opt_bool(map, "enabled")?);
    let next = explicit.unwrap_or(!prev);
    session.set_ribbon_collapsed(next);
    Ok((
        prev != next,
        json!({ "ribbonCollapsed": next, "collapsed": next }),
    ))
}

pub(crate) fn core_properties_to_json(props: &DocumentCoreProperties) -> Value {
    json!({
        "title": props.title,
        "subject": props.subject,
        "creator": props.creator,
        "keywords": props.keywords,
        "description": props.description,
        "category": props.category,
        "lastModifiedBy": props.last_modified_by,
        "created": props.created,
        "modified": props.modified,
    })
}

pub(super) fn merge_core_prop_field(
    patch: Option<Option<String>>,
    existing: Option<String>,
) -> Option<String> {
    match patch {
        None => existing,
        Some(None) => None,
        Some(Some(s)) if s.is_empty() => None,
        Some(Some(s)) => Some(s),
    }
}

pub(super) fn resolve_creator_patch(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Option<String>>, CommandError> {
    let creator = parse_double_opt_str(map, "creator")?;
    let author = parse_double_opt_str(map, "author")?;
    match (creator, author) {
        (Some(c), Some(a)) if c != a => Err(CommandError::BadRequest(
            "conflicting `creator` and `author` values".to_owned(),
        )),
        (Some(c), _) => Ok(Some(c)),
        (None, Some(a)) => Ok(Some(a)),
        (None, None) => Ok(None),
    }
}

pub(super) fn parse_first_page_number_patch(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Option<u32>>, CommandError> {
    let Some(raw) = map.get("firstPageNumber") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(Some(None));
    }
    let Some(n) = raw.as_u64().and_then(|v| u32::try_from(v).ok()) else {
        return Err(CommandError::BadRequest(
            "`firstPageNumber` must be an integer 1..=10000 or null".to_owned(),
        ));
    };
    if !(1..=10_000).contains(&n) {
        return Err(CommandError::BadRequest(
            "`firstPageNumber` must be within 1..=10000".to_owned(),
        ));
    }
    Ok(Some(Some(n)))
}

pub(super) fn parse_custom_properties_patch(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Vec<DocumentCustomProperty>>, CommandError> {
    let Some(raw) = map.get("custom") else {
        return Ok(None);
    };
    let parsed: Vec<DocumentCustomProperty> = serde_json::from_value(raw.clone())
        .map_err(|e| CommandError::BadRequest(format!("invalid `custom` properties array: {e}")))?;
    validate_custom_properties_list(&parsed)
        .map_err(|e| CommandError::BadRequest(e.to_string()))?;
    Ok(Some(parsed))
}

pub(super) fn exec_doc_set_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "title",
            "subject",
            "creator",
            "author",
            "keywords",
            "description",
            "category",
            "lastModifiedBy",
            "created",
            "modified",
            "firstPageNumber",
            "custom",
        ],
    )?;
    if map.is_empty() {
        return Err(CommandError::BadRequest(
            "doc.setProperties requires at least one property field".to_owned(),
        ));
    }

    let first_page_patch = parse_first_page_number_patch(map)?;
    let custom_patch = parse_custom_properties_patch(map)?;

    let prev = read_core_properties(session.package());
    let creator_patch = resolve_creator_patch(map)?;
    let next = DocumentCoreProperties {
        title: merge_core_prop_field(parse_double_opt_str(map, "title")?, prev.title.clone()),
        subject: merge_core_prop_field(parse_double_opt_str(map, "subject")?, prev.subject.clone()),
        creator: merge_core_prop_field(creator_patch, prev.creator.clone()),
        keywords: merge_core_prop_field(
            parse_double_opt_str(map, "keywords")?,
            prev.keywords.clone(),
        ),
        description: merge_core_prop_field(
            parse_double_opt_str(map, "description")?,
            prev.description.clone(),
        ),
        category: merge_core_prop_field(
            parse_double_opt_str(map, "category")?,
            prev.category.clone(),
        ),
        last_modified_by: merge_core_prop_field(
            parse_double_opt_str(map, "lastModifiedBy")?,
            prev.last_modified_by.clone(),
        ),
        created: merge_core_prop_field(parse_double_opt_str(map, "created")?, prev.created.clone()),
        modified: merge_core_prop_field(
            parse_double_opt_str(map, "modified")?,
            prev.modified.clone(),
        ),
    };
    next.validate()
        .map_err(|e| CommandError::BadRequest(e.to_string()))?;

    let mut mutated = false;
    if next != prev {
        session.apply_lifecycle_op(
            &LifecycleOp::SetCoreProperties(next.clone()),
            TransactionOptions::interactive(),
        )?;
        mutated = true;
    }
    if let Some(next_custom) = custom_patch
        && next_custom != read_custom_properties(session.package())
    {
        session.apply_lifecycle_op(
            &LifecycleOp::SetCustomProperties(next_custom),
            TransactionOptions::interactive(),
        )?;
        mutated = true;
    }
    if let Some(start) = first_page_patch
        && start != read_first_section_page_number_start(session.package())
    {
        session.transact_story(
            StoryScope::Body,
            [TreeDocOp::SetSectionPageNumberStart { start }],
            TransactionOptions::interactive(),
        )?;
        mutated = true;
    }

    Ok((
        mutated,
        json!({
            "core": core_properties_to_json(&next),
            "custom": read_custom_properties(session.package()),
            "firstPageNumber": read_first_section_page_number_start(session.package()),
        }),
    ))
}

pub(super) fn exec_doc_set_default_tab_stop(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["twips", "pt"])?;
    let twips_opt = map
        .get("twips")
        .map(|v| {
            v.as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(|| CommandError::BadRequest("`twips` must be an integer".to_owned()))
        })
        .transpose()?;
    let pt_opt = opt_f64(map, "pt")?;
    let twips = match (twips_opt, pt_opt) {
        (Some(t), None) => t,
        (None, Some(pt)) if pt.is_finite() && (0.05..=1584.0).contains(&pt) => {
            (pt * 20.0).round() as i32
        }
        (None, Some(_)) => {
            return Err(CommandError::BadRequest(
                "`pt` must be within 0.05..=1584.0".to_owned(),
            ));
        }
        _ => {
            return Err(CommandError::BadRequest(
                "doc.setDefaultTabStop requires either `twips` or `pt`".to_owned(),
            ));
        }
    };
    if !(1..=31_680).contains(&twips) {
        return Err(CommandError::BadRequest(
            "`twips` must be within 1..=31680".to_owned(),
        ));
    }
    session.apply_lifecycle_op(
        &LifecycleOp::SetDefaultTabStop { twips },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "twips": twips })))
}

pub(super) fn serialize_template_outcome(
    outcome: &TemplateUpdateOutcome,
) -> (Value, Vec<rocx_contracts::ImportWarning>) {
    match outcome {
        TemplateUpdateOutcome::NoAttachedTemplate => (json!({ "status": "none" }), Vec::new()),
        TemplateUpdateOutcome::UpdateDisabled => (json!({ "status": "disabled" }), Vec::new()),
        TemplateUpdateOutcome::RequiresUserConsent {
            raw_target,
            local_path,
        } => (
            json!({
                "status": "requiresConsent",
                "target": raw_target,
                "localPath": local_path.to_string_lossy()
            }),
            Vec::new(),
        ),
        TemplateUpdateOutcome::Blocked {
            raw_target,
            policy: _,
            reason,
        } => (
            json!({
                "status": "blocked",
                "target": raw_target,
                "reason": reason
            }),
            Vec::new(),
        ),
        TemplateUpdateOutcome::UpdatedFromTemplate {
            target,
            report: _,
            warnings,
        } => (
            json!({
                "status": "updated",
                "target": target.to_string_lossy()
            }),
            warnings.clone(),
        ),
    }
}

pub(super) fn strip_verbatim_disk_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = path.components().next()
            && matches!(prefix.kind(), Prefix::VerbatimDisk(_))
            && let Some(s) = path.to_str()
            && s.len() < 248
            && let Some(rest) = s.strip_prefix(r"\\?\")
        {
            return PathBuf::from(rest);
        }
    }
    path
}

pub(super) fn templates_config_from_map(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<TemplatesConfig, CommandError> {
    let mut cfg = TemplatesConfig::default();
    if let Some(dir_str) = opt_str(map, "templatesDir")? {
        let canon_dir = resolve_read_dir_str(session, dir_str)?;
        cfg.templates_dir = Some(strip_verbatim_disk_prefix(canon_dir));
        return Ok(cfg);
    }
    if session.sandbox().is_confined() {
        cfg.templates_dir = cfg
            .templates_dir
            .take()
            .and_then(|dir| session.sandbox().resolve_read_dir(&dir).ok())
            .map(strip_verbatim_disk_prefix);
    }
    Ok(cfg)
}

pub(crate) fn write_document_bytes(
    sandbox: &PathSandbox,
    raw_path: &Path,
    bytes: &[u8],
) -> Result<PathBuf, CommandError> {
    write_atomic_bytes(sandbox, raw_path, bytes)
}

pub(super) fn parse_import_format(raw: &str) -> Result<FormatId, CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "docx" => Ok(FormatId::Docx),
        "dotx" => Ok(FormatId::Dotx),
        "docm" => Ok(FormatId::Docm),
        "dotm" => Ok(FormatId::Dotm),
        "doc" => Ok(FormatId::Doc),
        "md" | "markdown" => Ok(FormatId::Markdown),
        "odt" => Ok(FormatId::Odt),
        "fodt" => Ok(FormatId::Fodt),
        "hwpx" => Ok(FormatId::Hwpx),
        "pdf" => Ok(FormatId::Pdf),
        "rtf" => Ok(FormatId::Rtf),
        "txt" | "plaintext" | "plain_text" | "plain-text" => Ok(FormatId::PlainText),
        "html" | "htm" => Ok(FormatId::Html),
        "epub" => Ok(FormatId::Epub),
        "wpd" | "wp" | "wp5" | "wp6" | "wordperfect" => Ok(FormatId::Wpd),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported open format `{raw}`"
        ))),
    }
}

pub(super) fn parse_export_format(raw: &str) -> Result<FormatId, CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "md" | "markdown" => Ok(FormatId::Markdown),
        "odt" => Ok(FormatId::Odt),
        "fodt" => Ok(FormatId::Fodt),
        "hwpx" => Ok(FormatId::Hwpx),
        "pdf" => Ok(FormatId::Pdf),
        "docx" => Ok(FormatId::Docx),
        "dotx" => Ok(FormatId::Dotx),
        "docm" => Ok(FormatId::Docm),
        "dotm" => Ok(FormatId::Dotm),
        "rtf" => Ok(FormatId::Rtf),
        "txt" | "plaintext" | "plain_text" | "plain-text" => Ok(FormatId::PlainText),
        "html" | "htm" => Ok(FormatId::Html),
        "epub" => Ok(FormatId::Epub),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported export format `{raw}`"
        ))),
    }
}

pub(super) fn infer_export_format(path: &Path) -> Result<FormatId, CommandError> {
    EditorSession::infer_format_from_path(path).ok_or_else(|| {
        CommandError::BadRequest(format!(
            "cannot infer export format from `{}`",
            path.display()
        ))
    })
}
