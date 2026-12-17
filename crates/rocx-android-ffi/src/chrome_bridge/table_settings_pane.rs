use super::{
    A11yJsonCollector, AndroidChromeSlot, AndroidClassicMenu, AndroidClassicMenuEntry,
    AndroidClassicToolbar, AndroidFfiError, AndroidRibbonGroup, AndroidRibbonTab, BTreeMap,
    BTreeSet, CLASSIC_MENUS, CLASSIC_TOOLBARS, Catalog, ChromeMode, ClassicMenuItem, CommandId,
    CommandRequest, CommentService, CustomKeymap, DEFAULT_QAT_SLOTS, EditorSession,
    EffectiveShortcutEntry, KeyPlatform, Locale, MAX_CLASSIC_SUBMENU_DEPTH, MAX_STYLE_CHAIN_DEPTH,
    OoxmlElement, OoxmlNode, OoxmlPackage, RIBBON_TABS, RevisionInventory, SlotDispatchKind,
    SlotShape, StoryScope, StyleDefinition, StyleKind, TextDirection, Value, catalog,
    collect_drawing_attrs, collect_grid_widths, context_is_active, execute_slot,
    find_element_in_part, find_enclosing_table_for_para, format_chord, json,
    list_effective_shortcuts, list_styles, markup_mode_str, read_drawing_decorative,
    resolve_col_index, revision_kind_str, sanitize_qat_slots, shortcut_action_id, slot_descriptor,
    slot_state,
};

pub(crate) fn ribbon_projection(session: &EditorSession) -> Vec<AndroidRibbonTab> {
    let cat = catalog(session.locale());
    let shortcuts = list_effective_shortcuts(KeyPlatform::Windows, &CustomKeymap::default());
    RIBBON_TABS
        .iter()
        .map(|tab| {
            let visible = tab
                .context
                .is_none_or(|ctx| context_is_active(session, ctx));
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

pub(super) fn flatten_menu_items(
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

pub(super) fn project_slot(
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

pub(super) const fn shape_str(shape: SlotShape) -> &'static str {
    match shape {
        SlotShape::Icon => "icon",
        SlotShape::Stepper => "stepper",
        SlotShape::Dropdown => "dropdown",
        SlotShape::ColorSplit => "color_split",
    }
}

pub(super) const fn dispatch_kind_str(kind: SlotDispatchKind) -> &'static str {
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

pub(super) fn slot_mutates_selection_or_view(slot_id: &str) -> bool {
    slot_id.starts_with("view.") || slot_id.starts_with("edit.") || slot_id.starts_with("review.")
}

pub(super) fn shortcut_label_for_slot(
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

pub(super) fn mapped_shortcut_action(slot_id: &str) -> Option<String> {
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

pub(super) fn build_navigation_pane_json(
    session: &mut EditorSession,
) -> Result<Value, AndroidFfiError> {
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

pub(super) fn build_styles_pane_json(
    session: &mut EditorSession,
) -> Result<Value, AndroidFfiError> {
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

pub(super) fn build_style_inspector_pane_json(session: &EditorSession) -> Value {
    let styles = list_styles(session.package());
    let styles_by_id: BTreeMap<String, StyleDefinition> = styles
        .into_iter()
        .map(|s| (s.style_id.clone(), s))
        .collect();
    let (active_p_style, active_c_style) = active_style_ids(session);
    let p_style_id = active_p_style.unwrap_or_else(|| "Normal".to_owned());
    let chain = resolve_style_chain(&styles_by_id, &p_style_id);
    let p_style_name = chain.first().map(|s| display_style_name(s));
    let inheritance_chain: Vec<String> =
        chain.iter().rev().map(|s| display_style_name(s)).collect();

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

pub(super) fn build_comments_pane_json(session: &EditorSession) -> Result<Value, AndroidFfiError> {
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

pub(super) fn build_reviewing_pane_json(session: &EditorSession) -> Result<Value, AndroidFfiError> {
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

pub(super) fn build_version_history_pane_json(
    session: &mut EditorSession,
) -> Result<Value, AndroidFfiError> {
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
    let cmd =
        CommandId::new("version.list").map_err(|e| AndroidFfiError::internal(e.to_string()))?;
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

pub(super) fn build_image_settings_pane_json(session: &EditorSession) -> Value {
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

pub(super) fn build_table_settings_pane_json(session: &EditorSession) -> Value {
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

pub(super) fn story_part_ref<'a>(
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

pub(super) fn find_wml_child<'a>(elem: &'a OoxmlElement, name: &str) -> Option<&'a OoxmlElement> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml(name))
        .map(std::convert::AsRef::as_ref)
}

pub(super) fn active_style_ids(session: &EditorSession) -> (Option<String>, Option<String>) {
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

pub(super) fn resolve_style_chain<'a>(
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

pub(super) fn display_style_name(def: &StyleDefinition) -> String {
    if def.name.trim().is_empty() {
        def.style_id.clone()
    } else {
        def.name.clone()
    }
}

pub(super) fn collect_direct_overrides(session: &EditorSession) -> (Vec<String>, Vec<String>) {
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

pub(super) fn collect_child_names_excluding(elem: &OoxmlElement, skip: &str) -> Vec<String> {
    elem.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.local_name.as_ref() != skip && e.local_name.as_ref() != "rPr")
        .map(|e| e.local_name.to_string())
        .collect()
}
