use super::*;

pub(super) fn visible_classic_menu_count() -> usize {
    CLASSIC_MENUS
        .iter()
        .filter(|menu| classic_menu_visible(menu))
        .count()
}

/// Returns `true` when a [`ClickEvent`] comes from non-mouse activation (keyboard or UIA Invoke).
#[must_use]
pub const fn should_activate_trigger_on_click(event: &ClickEvent) -> bool {
    !matches!(event, ClickEvent::Mouse(_))
}

/// Resolves the trigger bottom Y coordinate from optional painted bounds, falling back to `68.0`
/// when bounds are absent or have non-positive height.
#[must_use]
pub(crate) fn resolve_trigger_bottom_px(bounds: Option<Bounds<Pixels>>) -> f32 {
    bounds
        .filter(|b| b.size.height > px(0.0))
        .map_or(68.0, |b| f32::from(b.bottom()))
}

/// Projects all visible Classic Word 2010 dropdown menus strictly from `CLASSIC_MENUS`.
#[must_use]
pub fn visible_classic_menus(
    session: &EditorSession,
    chrome: &DesktopChromeState,
) -> Vec<ProjectedClassicMenu> {
    HostChromeRouter::project_classic_menus(session, chrome)
}

/// Projects visible Classic Word 2010 toolbars strictly from `CLASSIC_TOOLBARS` and visibility flags.
#[must_use]
pub fn visible_classic_toolbars(
    session: &EditorSession,
    chrome: &DesktopChromeState,
) -> Vec<ProjectedClassicToolbar> {
    HostChromeRouter::project_visible_classic_toolbars(session, chrome)
}

/// Toggles visibility of `Standard`, `Formatting`, or `Reviewing` toolbar and persists choice to `settings.json`.
pub fn toggle_classic_toolbar_visibility(
    state: &mut DocumentWindowState,
    toolbar: ClassicToolbarKind,
) -> bool {
    let new_visible = match toolbar {
        ClassicToolbarKind::Standard => {
            state.chrome.show_classic_standard_toolbar =
                !state.chrome.show_classic_standard_toolbar;
            state.chrome.show_classic_standard_toolbar
        }
        ClassicToolbarKind::Formatting => {
            state.chrome.show_classic_formatting_toolbar =
                !state.chrome.show_classic_formatting_toolbar;
            state.chrome.show_classic_formatting_toolbar
        }
        ClassicToolbarKind::Reviewing => {
            state.chrome.show_classic_reviewing_toolbar =
                !state.chrome.show_classic_reviewing_toolbar;
            state.chrome.show_classic_reviewing_toolbar
        }
        ClassicToolbarKind::Redaction => {
            state.chrome.show_classic_redaction_toolbar =
                !state.chrome.show_classic_redaction_toolbar;
            state.chrome.show_classic_redaction_toolbar
        }
    };
    let _ = state.sync_and_persist_settings();
    new_visible
}

/// Returns all `rocx-i18n` keys referenced by Classic Menus, Submenus, and Toolbars.
#[must_use]
pub fn all_classic_menu_label_keys() -> Vec<&'static str> {
    let mut keys = Vec::new();
    for menu in CLASSIC_MENUS {
        push_unique_key(&mut keys, menu.label_key);
        collect_classic_item_keys(menu.items, &mut keys);
    }
    for tb in CLASSIC_TOOLBARS {
        push_unique_key(&mut keys, tb.label_key);
        for slot_id in tb.slots {
            push_slot_keys(&mut keys, slot_id);
        }
    }
    for extra in [
        "classicMenu.toolbars",
        "classicMenu.toolbarStandard",
        "classicMenu.toolbarFormatting",
        "classicToolbar.reviewing",
        "classicToolbar.redaction",
        "review.allMarkup",
        "review.simpleMarkup",
        "review.noMarkup",
        "review.original",
        "review.showComments",
        "review.showInsertionsDeletions",
        "review.showFormatting",
        "review.reviewers",
        "reviewers.all",
        "desktop.recentFiles",
        "desktop.saveAsTemplate",
        "desktop.fileNewFromTemplate",
        "desktop.browse",
        "file.startScreen",
        "titleBar.menuBarAriaLabel",
        "stylesDialog.manageStyles",
    ] {
        push_unique_key(&mut keys, extra);
    }
    keys
}

pub(super) fn push_unique_key(keys: &mut Vec<&'static str>, key: &'static str) {
    if !keys.contains(&key) {
        keys.push(key);
    }
}

pub(super) fn push_slot_keys(keys: &mut Vec<&'static str>, slot_id: &str) {
    if let Some(desc) = slot_descriptor(slot_id) {
        push_unique_key(keys, desc.label_key);
        if let Some(tip) = desc.tooltip_key {
            push_unique_key(keys, tip);
        }
    }
}

pub(super) fn collect_classic_item_keys(items: &[ClassicMenuItem], keys: &mut Vec<&'static str>) {
    for item in items {
        match item {
            ClassicMenuItem::Slot(slot_id) => push_slot_keys(keys, slot_id),
            ClassicMenuItem::Separator => {}
            ClassicMenuItem::Submenu { label_key, items } => {
                push_unique_key(keys, label_key);
                collect_classic_item_keys(items, keys);
            }
        }
    }
}

/// Returns `Some(max_height_px)` when a Classic menu requires scrolling to stay
/// strictly below `trigger_bottom_px` inside `viewport_height_px`.
#[must_use]
pub(crate) fn classic_menu_scroll_max_height(
    item_count: usize,
    separator_count: usize,
    trigger_bottom_px: f32,
    viewport_height_px: f32,
) -> Option<f32> {
    classic_menu_scroll_max_height_for_scale(
        item_count,
        separator_count,
        trigger_bottom_px,
        viewport_height_px,
        1.0,
    )
}

/// Scale-aware variant of [`classic_menu_scroll_max_height`] accounting for `window.rem_size()`.
#[must_use]
pub(crate) fn classic_menu_scroll_max_height_for_scale(
    item_count: usize,
    separator_count: usize,
    trigger_bottom_px: f32,
    viewport_height_px: f32,
    rem_scale: f32,
) -> Option<f32> {
    if (item_count == 0 && separator_count == 0)
        || !trigger_bottom_px.is_finite()
        || !viewport_height_px.is_finite()
        || !rem_scale.is_finite()
    {
        return None;
    }
    let scale = rem_scale.max(0.75);
    let available_below =
        (viewport_height_px - trigger_bottom_px - CLASSIC_MENU_BELOW_RESERVE_PX).max(120.0);
    let estimated_height =
        (item_count as f32 * 30.0 + separator_count as f32 * 12.0 + 20.0) * scale;
    (estimated_height > available_below).then_some(available_below)
}

/// Counts top-level items and separators rendered by [`build_classic_popup_menu`],
/// including injected File/View/Tools entries and `PopupMenu::separator()` deduplication.
pub(crate) fn count_classic_menu_entries(
    menu_def: &ProjectedClassicMenu,
    data: &ClassicMenuBuildData,
) -> (usize, usize) {
    let mut item_count = 0usize;
    let mut separator_count = 0usize;
    let mut prev_was_separator = true;

    for item in &menu_def.items {
        match item {
            ProjectedClassicMenuItem::Separator => {
                if !prev_was_separator {
                    separator_count += 1;
                    prev_was_separator = true;
                }
            }
            ProjectedClassicMenuItem::Submenu { .. } => {
                item_count += 1;
                prev_was_separator = false;
            }
            ProjectedClassicMenuItem::Slot(slot) => {
                item_count += 1;
                prev_was_separator = false;
                if menu_def.id == "file"
                    && slot.descriptor.id == "file.saveAs"
                    && data
                        .feature_visibility
                        .is_enabled(FeatureGroup::StylesAndTemplates)
                {
                    item_count += 1;
                }
                if menu_def.id == "file"
                    && slot.descriptor.id == "file.properties"
                    && !data.recent_files.is_empty()
                {
                    separator_count += 1;
                    item_count += 1;
                }
            }
        }
    }

    if menu_def.id == "file" && data.workspace_menu.is_some() {
        item_count += 1;
    }
    if menu_def.id == "file" && !data.edition_file_actions.is_empty() {
        item_count += data.edition_file_actions.len();
    }
    if menu_def.id == "tools" && !data.edition_tools.is_empty() {
        item_count += data.edition_tools.len();
        separator_count += 1;
    }
    if menu_def.id == "view" {
        if !prev_was_separator {
            separator_count += 1;
        }
        item_count += 1;
    }

    (item_count, separator_count)
}

/// Builds the GPUI `PopupMenu` entity for one projected Classic top-level menu.
pub(crate) fn build_classic_popup_menu(
    menu_def: ProjectedClassicMenu,
    mut data: ClassicMenuBuildData,
    canvas_focus: FocusHandle,
    trigger_bottom_px: f32,
    window: &mut Window,
    cx: &mut App,
) -> Entity<PopupMenu> {
    let (item_count, separator_count) = count_classic_menu_entries(&menu_def, &data);
    let viewport_height_px = f32::from(window.viewport_size().height);
    let rem_scale = (f32::from(window.rem_size()) / 16.0).max(0.75);
    let scroll_max_height = if (rem_scale - 1.0).abs() <= f32::EPSILON {
        classic_menu_scroll_max_height(
            item_count,
            separator_count,
            trigger_bottom_px,
            viewport_height_px,
        )
    } else {
        classic_menu_scroll_max_height_for_scale(
            item_count,
            separator_count,
            trigger_bottom_px,
            viewport_height_px,
            rem_scale,
        )
    };
    data.scrollbar_gutter_px = if scroll_max_height.is_some() {
        CLASSIC_MENU_SCROLLBAR_GUTTER_PX
    } else {
        0.0
    };

    PopupMenu::build(window, cx, move |menu, window, menu_cx| {
        let mut popup = menu.action_context(canvas_focus);
        if let Some(max_h) = scroll_max_height {
            popup = popup.max_h(px(max_h)).scrollable(true);
        }
        let menu_id = menu_def.id;
        if menu_id == "tools" && !data.edition_tools.is_empty() {
            for (label, dispatch) in &data.edition_tools {
                let dispatch = Rc::clone(dispatch);
                popup = popup.item(
                    classic_leaf_popup_menu_item(label.clone(), None, data.scrollbar_gutter_px)
                        .icon(lucide_15_icon(IconName::FileText))
                        .on_click(move |_, win, app| dispatch(win, app)),
                );
            }
            popup = popup.separator();
        }
        popup =
            append_projected_menu_items(popup, menu_id, &menu_def.items, &data, window, menu_cx);
        if menu_id == "view" {
            popup = append_view_toolbars_submenu(popup, &data, window, menu_cx);
        }
        popup
    })
}

pub(super) fn append_projected_menu_items(
    mut menu: PopupMenu,
    menu_id: &'static str,
    items: &[ProjectedClassicMenuItem],
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    for item in items {
        match item {
            ProjectedClassicMenuItem::Separator => {
                menu = menu.separator();
            }
            ProjectedClassicMenuItem::Submenu { label, items } => {
                let sub_items = items.clone();
                let sub_data = data.clone();
                menu = menu.submenu(label.clone(), window, cx, move |sub, win, sub_cx| {
                    append_projected_menu_items(sub, menu_id, &sub_items, &sub_data, win, sub_cx)
                });
            }
            ProjectedClassicMenuItem::Slot(slot) => {
                menu = append_projected_slot_item(menu, slot, data, window, cx);
                if menu_id == "file"
                    && slot.descriptor.id == "file.saveAs"
                    && data
                        .feature_visibility
                        .is_enabled(FeatureGroup::StylesAndTemplates)
                {
                    let on_save_tpl = Rc::clone(&data.on_save_as_template);
                    menu = menu.item(
                        classic_leaf_popup_menu_item(
                            data.save_template_label.clone(),
                            None,
                            data.scrollbar_gutter_px,
                        )
                        .icon(lucide_15_icon(IconName::LayoutTemplate))
                        .on_click(move |_, win, app| on_save_tpl(win, app)),
                    );
                }
                if menu_id == "file" && slot.descriptor.id == "file.properties" {
                    if let Some(ws) = data.workspace_menu.clone() {
                        menu = menu.submenu(ws.labels.title, window, cx, move |sub, _, _| {
                            ws.populate(sub)
                        });
                    }
                    for (label, dispatch) in &data.edition_file_actions {
                        let dispatch = Rc::clone(dispatch);
                        menu = menu.item(
                            classic_leaf_popup_menu_item(
                                label.clone(),
                                None,
                                data.scrollbar_gutter_px,
                            )
                            .icon(lucide_15_icon(IconName::FilePlus))
                            .on_click(move |_, win, app| dispatch(win, app)),
                        );
                    }
                    menu = append_file_recent_submenu(menu, data, window, cx);
                }
            }
        }
    }
    menu
}

pub(super) fn append_projected_slot_item(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let slot_id = slot.descriptor.id;
    match slot_id {
        "view.gridConfig" => append_grid_config_submenu(menu, slot, data, window, cx),
        "view.zoom" => append_zoom_submenu(menu, slot, data, window, cx),
        "styles.gallery" => append_styles_submenu(menu, slot, data, window, cx),
        "design.themes" => append_design_themes_submenu(menu, slot, data, window, cx),
        "design.colors" => append_design_colors_submenu(menu, slot, data, window, cx),
        "design.fonts" => append_design_fonts_submenu(menu, slot, data, window, cx),
        "design.pageColor" => append_page_color_submenu(menu, slot, data, window, cx),
        "layout.columns" => append_columns_submenu(menu, slot, data, window, cx),
        "layout.lineNumbers" => append_line_numbers_submenu(menu, slot, data, window, cx),
        "image.colorMode" => append_string_presets_submenu(
            menu,
            slot,
            data,
            image_color_mode_presets(catalog(data.locale)),
            window,
            cx,
        ),
        "image.wrap" | "shape.wrap" => append_string_presets_submenu(
            menu,
            slot,
            data,
            image_wrap_presets(catalog(data.locale)),
            window,
            cx,
        ),
        "shape.outlineDash" => append_string_presets_submenu(
            menu,
            slot,
            data,
            shape_dash_presets(catalog(data.locale)),
            window,
            cx,
        ),
        "shape.fillColor" | "shape.outlineColor" => {
            append_shape_color_submenu(menu, slot, data, window, cx)
        }
        "bibliography.style" => append_citation_style_submenu(menu, slot, data, window, cx),
        "insert.table" => append_table_submenu(menu, slot, data, window, cx),
        "review.markup_mode" => append_markup_mode_submenu(menu, slot, data, window, cx),
        "review.show_markup" => append_show_markup_submenu(menu, slot, data, window, cx),
        "file.newFromTemplate" if !data.personal_templates.is_empty() => {
            append_templates_submenu(menu, slot, data, window, cx)
        }
        _ => menu.item(build_leaf_slot_item(slot, data)),
    }
}

pub(super) fn is_checkable_menu_slot(slot_id: &str) -> bool {
    matches!(
        slot_id,
        "view.printLayout"
            | "view.webLayout"
            | "view.draftView"
            | "view.outlineView"
            | "view.readMode"
            | "view.fullScreen"
            | "view.printPreview"
            | "view.singlePage"
            | "view.multiPage"
            | "view.bookView"
            | "view.hideWhitespace"
            | "view.splitView"
            | "view.splitSideBySide"
            | "view.chrome_mode"
            | "view.direction"
            | "view.ruler"
            | "view.darkCanvas"
            | "view.gridlines"
            | "view.snapToGrid"
            | "view.baselineGrid"
            | "view.boundaries"
            | "view.styleSpotlight"
            | "view.languageTags"
            | "view.paragraphMarks"
            | "view.navigationPane"
            | "styles.manage"
            | "layout.paragraphComposer"
            | "paragraph.listBullet"
            | "paragraph.listOrdered"
            | "review.track_changes"
            | "review.reviewing_pane"
            | "comment.show_pane"
            | "version.history"
            | "form.designMode"
    )
}

#[must_use]
pub(super) fn resolve_classic_leaf_row_layout(
    shortcut: Option<String>,
    scrollbar_gutter_px: f32,
) -> (Option<String>, Option<f32>) {
    let sc = shortcut.filter(|s| !s.is_empty());
    let gutter = (scrollbar_gutter_px.is_finite() && scrollbar_gutter_px > 0.0)
        .then_some(scrollbar_gutter_px);
    (sc, gutter)
}

/// Computes `(popup_max_width_px, text_max_width_px)` for the Classic `File -> Recent` submenu,
/// bounded by `PopupMenu`'s default rem cap and the current viewport width.
#[must_use]
pub(super) fn resolve_recent_submenu_max_widths_px(
    viewport_width_px: f32,
    rem_size_px: f32,
) -> (f32, f32) {
    let rem = if rem_size_px.is_finite() && rem_size_px > 0.0 {
        rem_size_px.clamp(8.0, 48.0)
    } else {
        16.0
    };
    let default_popup = RECENT_SUBMENU_DEFAULT_MAX_WIDTH_REMS * rem;
    let chrome_px = RECENT_SUBMENU_ITEM_CHROME_REMS * rem;
    let min_popup =
        (RECENT_SUBMENU_MIN_TEXT_WIDTH_PX + chrome_px).max(RECENT_SUBMENU_MIN_POPUP_WIDTH_PX);
    let popup_max = if viewport_width_px.is_finite() && viewport_width_px > 0.0 {
        default_popup.min((viewport_width_px - RECENT_SUBMENU_VIEWPORT_MARGIN_PX).max(min_popup))
    } else {
        default_popup
    };
    let text_max = popup_max - chrome_px;
    (popup_max, text_max)
}

pub(super) fn classic_leaf_popup_menu_item(
    label: String,
    shortcut: Option<String>,
    scrollbar_gutter_px: f32,
) -> PopupMenuItem {
    let (sc, gutter) = resolve_classic_leaf_row_layout(shortcut, scrollbar_gutter_px);
    let Some(gutter_px) = gutter else {
        return popup_menu_item_with_shortcut(label, sc);
    };
    PopupMenuItem::element(move |_, cx| {
        let mut row = h_flex()
            .flex_row_dir(cx)
            .flex_1()
            .w_full()
            .min_w_0()
            .gap_6()
            .items_center()
            .justify_between()
            .pr(px(gutter_px))
            .child(div().flex_1().min_w_0().truncate().child(label.clone()));
        if let Some(sc) = &sc {
            row = row.child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(sc.clone()),
            );
        }
        row
    })
}

pub(super) fn build_leaf_slot_item(
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
) -> PopupMenuItem {
    let slot_id = slot.descriptor.id;
    let enabled = slot.state.enabled;
    let payload_override = if slot_id == "file.updateAttachedTemplate" {
        data.update_template_payload.clone()
    } else {
        None
    };
    let on_slot = Rc::clone(&data.on_slot);
    let shortcut = shortcut_label_for_slot(slot_id, &data.custom_shortcuts);
    let label = if crate::chrome_router::slot_opens_dialog_in_menu(slot_id) {
        crate::chrome_router::ensure_menu_ellipsis(slot.label.clone())
    } else {
        slot.label.clone()
    };
    let mut item =
        classic_leaf_popup_menu_item(label, shortcut, data.scrollbar_gutter_px).disabled(!enabled);
    if is_checkable_menu_slot(slot_id) {
        item = item.checked(slot.state.active);
    } else {
        item = item.icon(lucide_15_icon(slot_icon(slot_id)));
    }
    item.on_click(move |_, window, cx| {
        on_slot(slot_id, payload_override.clone(), window, cx);
    })
}

pub(super) fn append_grid_config_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let grid_prefix = cat.translate("view.gridConfig");
    let base_prefix = cat.translate("view.baselineGrid");
    let grid = data.grid_config.sanitized();
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for &pt in GRID_SPACING_PRESETS_PT {
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::new(format!("{grid_prefix} — {pt:.0} pt"))
                    .checked((grid.grid_spacing_pt - pt).abs() < 0.05)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d(
                            "view.gridConfig",
                            Some(json!({ "gridSpacingPt": pt })),
                            win,
                            app,
                        );
                    }),
            );
        }
        sub = sub.separator();
        for &pt in BASELINE_STEP_PRESETS_PT {
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::new(format!("{base_prefix} — {pt:.0} pt"))
                    .checked((grid.baseline_step_pt - pt).abs() < 0.05)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d(
                            "view.gridConfig",
                            Some(json!({ "baselineStepPt": pt })),
                            win,
                            app,
                        );
                    }),
            );
        }
        sub
    })
}

pub(super) fn append_markup_mode_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let locale = data.locale;
    let current_mode = data.markup_mode;
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (wire, mode, label) in markup_mode_presets(catalog(locale)) {
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::new(label)
                    .checked(mode == current_mode)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d(
                            "review.markup_mode",
                            Some(Value::String(wire.to_owned())),
                            win,
                            app,
                        );
                    }),
            );
        }
        sub
    })
}

pub(super) fn append_show_markup_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let locale = data.locale;
    let filter = data.markup_filter.clone();
    let reviewers = data.reviewers.clone();
    let author_colors = data.author_colors.clone();
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |sub, _, _| {
        populate_show_markup_menu(
            sub,
            catalog(locale),
            &filter,
            &reviewers,
            &author_colors,
            enabled,
            &dispatch,
        )
    })
}

pub(super) fn append_zoom_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let current_zoom = data.zoom;
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (factor, lbl) in zoom_presets() {
            let checked = ((factor - current_zoom).abs() * 100.0) < 0.5;
            let d = Rc::clone(&dispatch);
            let val = json!(*factor);
            sub = sub.item(
                PopupMenuItem::new((*lbl).to_owned())
                    .checked(checked)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d("view.zoom", Some(val.clone()), win, app);
                    }),
            );
        }
        sub
    })
}

pub(super) fn append_styles_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let styles = data.styles.clone();
    let active_id = data.active_style_id.clone();
    let manage_label = data.manage_styles_label.clone();
    let manage_enabled = data.manage_styles_enabled;
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for st in &styles {
            let sid = st.style_id.clone();
            let is_cur = active_id.as_deref() == Some(sid.as_str());
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::new(st.display_name.clone())
                    .checked(is_cur)
                    .disabled(!enabled)
                    .on_click(move |_, win, app| {
                        d("styles.gallery", Some(Value::String(sid.clone())), win, app);
                    }),
            );
        }
        let d_manage = Rc::clone(&dispatch);
        sub.separator().item(
            PopupMenuItem::new(manage_label.clone())
                .icon(lucide_15_icon(slot_icon("styles.manage")))
                .disabled(!manage_enabled)
                .on_click(move |_, win, app| {
                    d_manage("styles.manage", None, win, app);
                }),
        )
    })
}

pub(super) fn append_design_themes_submenu(
    menu: PopupMenu,
    slot: &ProjectedSlot,
    data: &ClassicMenuBuildData,
    window: &mut Window,
    cx: &mut Context<PopupMenu>,
) -> PopupMenu {
    let cat = catalog(data.locale);
    let items: Vec<(ThemePresetInfo, String, bool)> = THEME_PRESETS
        .iter()
        .map(|p| {
            let active =
                data.active_color_scheme == Some(p.id) && data.active_font_scheme == Some(p.id);
            (*p, cat.translate(p.label_key), active)
        })
        .collect();
    let dispatch = Rc::clone(&data.on_slot);
    let enabled = slot.state.enabled;
    menu.submenu(slot.label.clone(), window, cx, move |mut sub, _, _| {
        for (preset, label, active) in &items {
            let p = *preset;
            let text = label.clone();
            let d = Rc::clone(&dispatch);
            sub = sub.item(
                PopupMenuItem::element(move |_, cx| {
                    h_flex()
                        .flex_row_dir(cx)
                        .gap_2()
                        .items_center()
                        .child(theme_swatch_strip(&p, 3, cx))
                        .child(
                            div()
                                .text_xs()
                                .font_weight(FontWeight::MEDIUM)
                                .child(text.clone()),
                        )
                })
                .checked(*active)
                .disabled(!enabled)
                .on_click(move |_, win, app| {
                    d(
                        "design.themes",
                        Some(Value::String(p.id.to_owned())),
                        win,
                        app,
                    );
                }),
            );
        }
        sub
    })
}
