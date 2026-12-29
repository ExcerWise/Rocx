use super::{
    BTreeSet, BorderEdgeWrite, CommandError, DocumentProtectionEdit, EditorSession, KeyPlatform,
    LifecycleOp, MAX_STYLE_ID_LEN, MultilevelListSpec, OoxmlElement, OoxmlNode, OoxmlProperty,
    SECTION_PAGE_PRESETS, SectionPagePresetInfo, SelectionStyles, ShortcutKeyChord, StoryScope,
    StyleDefinition, StyleKind, StyleNumPr, StyleNumberingPresetReq, StyleOp, StylePatch,
    THEME_PRESETS, TabStopWrite, TableBorderWrite, TableCellVerticalAlignment, TableStyleRegion,
    ThemePresetInfo, TransactionOptions, TreeDocOp, Value, apply_paragraph_transform,
    check_selection_editable, chord_to_word_kcm, enabled_state, extract_run_d8_props_at_offset,
    extract_run_elem_d8_props, find_element_in_part, get_style, is_xml_safe, json,
    list_numbering_definitions, list_styles, localized_disabled, obj_or_empty, opt_bool, opt_str,
    opt_u32, overlapping_run_elements, parse_border_edges_array, parse_double_opt_str,
    parse_opt_prop_list, parse_style_kind, parse_tab_stops_array, read_document_protection,
    remove_props, req_str, run_elem_at_offset, run_slices_in_range, selected_run_ranges,
    story_part, u32_to_usize,
};

/// Looks up one built-in theme preset by case-insensitive identifier (`"Office"`, `"Facet"`, etc.).
#[must_use]
pub fn find_theme_preset(name: &str) -> Option<&'static ThemePresetInfo> {
    let trimmed = name.trim();
    THEME_PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(trimmed))
}

/// Looks up one built-in section page-layout preset by case-insensitive identifier.
#[must_use]
pub fn find_section_page_preset(name: &str) -> Option<&'static SectionPagePresetInfo> {
    let trimmed = name.trim();
    SECTION_PAGE_PRESETS
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(trimmed))
}

pub(super) fn can_always(_session: &EditorSession) -> super::super::CanExecuteState {
    enabled_state(false)
}

pub(super) fn can_section_preset(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    enabled_state(false)
}

pub(super) fn can_style_update_from_selection(
    session: &EditorSession,
) -> super::super::CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced && prot.edit != DocumentProtectionEdit::None {
        return localized_disabled(session, "disabledReason.viewing");
    }
    if story_part(session.package(), session.selection().story()).is_none() {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    enabled_state(false)
}

pub(super) fn can_style_select_all(session: &EditorSession) -> super::super::CanExecuteState {
    if !session.story_has_any_paragraph(&StoryScope::Body) {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    enabled_state(false)
}

pub(super) fn can_design_edit(session: &EditorSession) -> super::super::CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced && prot.edit != DocumentProtectionEdit::None {
        return localized_disabled(session, "disabledReason.viewing");
    }
    enabled_state(false)
}

pub(super) fn can_style_apply(session: &EditorSession) -> super::super::CanExecuteState {
    if let Some(reason_key) = check_selection_editable(session) {
        return localized_disabled(session, reason_key);
    }
    let active = active_non_default_style_present(session);
    enabled_state(active)
}

pub(super) fn active_non_default_style_present(session: &EditorSession) -> bool {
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

pub(super) fn find_child_wml<'a>(
    elem: &'a OoxmlElement,
    local_name: &str,
) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(local_name))
        .map(std::ops::Deref::deref)
}

pub(super) fn para_has_non_default_pstyle(para: &OoxmlElement) -> bool {
    find_child_wml(para, "pPr")
        .and_then(|ppr| find_child_wml(ppr, "pStyle"))
        .and_then(|ps| ps.wml_attr("val"))
        .is_some_and(|v| v != "Normal")
}

pub(super) fn rpr_has_non_default_rstyle(rpr: &OoxmlElement) -> bool {
    find_child_wml(rpr, "rStyle")
        .and_then(|rs| rs.wml_attr("val"))
        .is_some_and(|v| v != "DefaultParagraphFont")
}

pub(super) fn run_has_non_default_rstyle(run: &OoxmlElement) -> bool {
    find_child_wml(run, "rPr").is_some_and(rpr_has_non_default_rstyle)
}

pub(super) fn para_mark_has_non_default_rstyle(para: &OoxmlElement) -> bool {
    find_child_wml(para, "pPr")
        .and_then(|ppr| find_child_wml(ppr, "rPr"))
        .is_some_and(rpr_has_non_default_rstyle)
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
    for pid in super::super::formatting::selected_paragraphs(session, story, &ordered).ok()? {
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

pub(super) fn exec_style_apply(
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

pub(super) fn resolve_applicable_style_kind(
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

pub(super) fn apply_paragraph_style(
    session: &mut EditorSession,
    style_id: &str,
) -> Result<(bool, Value), CommandError> {
    apply_paragraph_transform(session, |props| {
        remove_props(props, &["pStyle"]);
        props.push(OoxmlProperty::val("pStyle", style_id));
    })?;
    Ok((true, json!({ "styleId": style_id, "kind": "paragraph" })))
}

pub(super) fn apply_character_style(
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

pub(super) fn build_character_style_ops(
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
        for pid in super::super::formatting::selected_paragraphs(session, story, ordered)? {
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

fn effective_style_redact(pkg: &rocx_store::OoxmlPackage, style_id: &str) -> bool {
    let mut cur = Some(style_id.to_owned());
    let mut seen = BTreeSet::new();
    for _ in 0..32 {
        let Some(id) = cur.take() else {
            break;
        };
        if !seen.insert(id.clone()) {
            break;
        }
        let Some(def) = get_style(pkg, &id) else {
            break;
        };
        if let Some(redact) = def.redact {
            return redact;
        }
        cur = def.based_on;
    }
    false
}

fn enrich_style_redact_fields(
    pkg: &rocx_store::OoxmlPackage,
    def: &StyleDefinition,
    value: &mut Value,
) {
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "redact".to_owned(),
            match def.redact {
                Some(b) => Value::Bool(b),
                None => Value::Null,
            },
        );
        obj.insert(
            "effectiveRedact".to_owned(),
            Value::Bool(effective_style_redact(pkg, &def.style_id)),
        );
    }
}

fn parse_opt_style_redact(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Option<bool>>, CommandError> {
    let Some(raw) = map.get("redact") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(Some(None));
    }
    raw.as_bool()
        .map(|b| Some(Some(b)))
        .ok_or_else(|| CommandError::BadRequest("`redact` must be a boolean or null".to_owned()))
}

pub(super) fn exec_style_list(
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
    let mut payload = serde_json::to_value(&styles)
        .map_err(|e| CommandError::InternalError(format!("style serialization error: {e}")))?;
    if let Some(arr) = payload.as_array_mut() {
        for (def, item) in styles.iter().zip(arr.iter_mut()) {
            enrich_style_redact_fields(session.package(), def, item);
        }
    }
    Ok((false, json!({ "styles": payload })))
}

pub(super) fn exec_style_get(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let style_id = req_str(map, "styleId")?;
    let def = get_style(session.package(), style_id)
        .ok_or_else(|| CommandError::BadRequest(format!("style `{style_id}` does not exist")))?;
    let mut payload = serde_json::to_value(&def)
        .map_err(|e| CommandError::InternalError(format!("style serialization error: {e}")))?;
    enrich_style_redact_fields(session.package(), &def, &mut payload);
    let shortcut = session
        .style_shortcuts()
        .into_iter()
        .find(|(id, _)| id == style_id)
        .map(|(_, chord)| chord);
    Ok((false, json!({ "style": payload, "shortcut": shortcut })))
}

pub(super) fn exec_style_list_shortcuts(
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

pub(super) fn current_key_platform() -> KeyPlatform {
    if cfg!(target_os = "macos") {
        KeyPlatform::MacOs
    } else {
        KeyPlatform::Windows
    }
}

pub(super) fn parse_opt_style_borders(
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

pub(super) fn parse_opt_style_tabs(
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

pub(super) fn parse_opt_style_num_pr(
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

pub(super) fn parse_opt_numbering_preset(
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
        .ok_or_else(|| {
            CommandError::BadRequest("`numberingPreset.ilvl` must be 0..=8".to_owned())
        })?;
    Ok(Some(StyleNumberingPresetReq { preset_id, ilvl }))
}

pub(super) fn parse_opt_style_shortcut(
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

pub(super) fn create_numbering_preset_for_style(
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

pub(super) fn exec_style_create(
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
    def.typography = parse_style_typography(map)?.unwrap_or_default();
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
    def.redact = opt_bool(map, "redact")?;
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

pub(super) fn exec_style_modify(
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
        typography: parse_style_typography(map)?,
        p_borders: parse_opt_style_borders(map)?,
        p_tabs: parse_opt_style_tabs(map)?,
        p_num_pr: parse_opt_style_num_pr(map)?,
        redact: parse_opt_style_redact(map)?,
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

pub(super) fn exec_style_delete(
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

pub(super) fn exec_style_rename(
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

pub(super) fn parse_table_style_region(raw: &str) -> Result<TableStyleRegion, CommandError> {
    if let Some(wml) = TableStyleRegion::from_wml_str(raw) {
        return Ok(wml);
    }
    serde_json::from_value(Value::String(raw.to_owned()))
        .map_err(|e| CommandError::BadRequest(format!("invalid table style region: {e}")))
}

pub(super) fn parse_cell_vertical_align(
    raw: &str,
) -> Result<TableCellVerticalAlignment, CommandError> {
    match raw {
        "top" => Ok(TableCellVerticalAlignment::Top),
        "center" => Ok(TableCellVerticalAlignment::Center),
        "bottom" => Ok(TableCellVerticalAlignment::Bottom),
        other => Err(CommandError::BadRequest(format!(
            "unsupported cellVerticalAlign `{other}`"
        ))),
    }
}

pub(super) fn parse_opt_cell_vertical_align(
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

pub(super) fn parse_opt_border_writes(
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

fn parse_style_typography(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<rocx_store::StyleTypography>, CommandError> {
    map.get("typography")
        .map(|raw| {
            serde_json::from_value(raw.clone())
                .map_err(|e| CommandError::BadRequest(format!("invalid typography: {e}")))
        })
        .transpose()
}
