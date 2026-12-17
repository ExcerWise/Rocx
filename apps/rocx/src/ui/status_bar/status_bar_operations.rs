use super::*;

pub(crate) fn story_part_ref<'a>(
    pkg: &'a OoxmlPackage,
    story: &StoryScope,
) -> Option<&'a OoxmlPart> {
    let part_id = match story {
        StoryScope::Body => pkg.main_part_id().clone(),
        StoryScope::HeaderFooter { rel_id } => {
            let rel = pkg
                .relationships()
                .find_by_id(Some(pkg.main_part_id()), rel_id)?;
            resolve_internal_target(Some(pkg.main_part_id()), &rel.raw_target).ok()?
        }
        StoryScope::NotesPart { note_kind } => {
            let name = match note_kind {
                NoteKind::Footnote => "word/footnotes.xml",
                NoteKind::Endnote => "word/endnotes.xml",
            };
            PartId::new(name).ok()?
        }
        StoryScope::Comments => PartId::new("word/comments.xml").ok()?,
    };
    pkg.part(&part_id)
}

pub(crate) fn find_wml_child<'a>(
    elem: &'a OoxmlElement,
    local_name: &str,
) -> Option<&'a OoxmlElement> {
    elem.children.iter().find_map(|node| match node {
        rocx_store::OoxmlNode::Element(child) if child.is_wml(local_name) => Some(&**child),
        _ => None,
    })
}

pub(super) fn is_run_like_element(elem: &OoxmlElement) -> bool {
    elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r"))
}

pub(super) fn is_unit_atom_element(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Tab | NodeKind::HardBreak | NodeKind::Drawing | NodeKind::NoteReference
    ) || (elem.namespace == XmlNamespace::Wml
        && matches!(
            elem.local_name.as_ref(),
            "tab"
                | "br"
                | "cr"
                | "drawing"
                | "footnoteReference"
                | "endnoteReference"
                | "noBreakHyphen"
                | "softHyphen"
                | "sym"
        ))
}

pub(super) fn is_skipped_inline_container(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::RunProperties
            | NodeKind::ParagraphProperties
            | NodeKind::ContentControlProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::FldChar
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "pPr"
                    | "rPr"
                    | "sdtPr"
                    | "sdtEndPr"
                    | "del"
                    | "moveFrom"
                    | "delText"
                    | "delInstrText"
                    | "instrText"
                    | "fldChar"
                    | "bookmarkStart"
                    | "bookmarkEnd"
                    | "commentRangeStart"
                    | "commentRangeEnd"
                    | "proofErr"
                    | "txbxContent"
            ))
}

pub(super) fn collect_inline_runs<'a>(
    nodes: &'a [OoxmlNode],
    depth: usize,
    cursor: &mut usize,
    out: &mut Vec<(usize, usize, &'a OoxmlElement)>,
) {
    if depth > MAX_RUN_WALK_DEPTH {
        return;
    }
    for node in nodes {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if is_run_like_element(elem) {
            let start = *cursor;
            let run_len = project_final_paragraph_text(elem).encode_utf16().count();
            *cursor = cursor.saturating_add(run_len);
            out.push((start, *cursor, elem));
        } else if is_unit_atom_element(elem) {
            *cursor = cursor.saturating_add(1);
        } else if !is_skipped_inline_container(elem) {
            collect_inline_runs(&elem.children, depth + 1, cursor, out);
        }
    }
}

/// Finds the active `w:r` run enclosing `utf16_offset` (including nested `w:hyperlink`, `w:sdt`, and `w:ins`).
#[must_use]
pub(crate) fn active_run_at_caret(para: &OoxmlElement, utf16_offset: u32) -> Option<&OoxmlElement> {
    let mut runs = Vec::new();
    let mut cursor = 0usize;
    collect_inline_runs(&para.children, 0, &mut cursor, &mut runs);
    let target = usize::try_from(utf16_offset).unwrap_or(usize::MAX);
    if let Some((_, _, run)) = runs.iter().find(|(s, e, _)| target >= *s && target < *e) {
        return Some(*run);
    }
    runs.iter()
        .rfind(|(s, e, _)| target >= *s && target <= *e)
        .or_else(|| runs.last())
        .map(|(_, _, run)| *run)
}

pub(super) fn resolve_effective_caret_run_style(
    session: &EditorSession,
    cascade: &StyleCascade,
    paragraph_style: &ResolvedParagraphStyle,
    ppr_opt: Option<&OoxmlElement>,
    run_opt: Option<&OoxmlElement>,
) -> ResolvedRunStyle {
    let fallback_rpr = run_opt.and_then(|r| find_wml_child(r, "rPr")).or_else(|| {
        if run_opt.is_none() {
            ppr_opt.and_then(|ppr| find_wml_child(ppr, "rPr"))
        } else {
            None
        }
    });
    let fallback_r_style = fallback_rpr
        .and_then(|rpr| find_wml_child(rpr, "rStyle"))
        .and_then(|el| el.wml_attr("val"));

    if session.selection().is_collapsed()
        && (session.pending_run_props().is_some()
            || session.pending_run_opentype().is_some()
            || session.pending_run_variations().is_some())
    {
        let pending = session.pending_run_props().unwrap_or(&[]);
        let pending_r_style = pending
            .iter()
            .find(|p| p.local_name == "rStyle")
            .and_then(|p| p.attributes.get("val").map(String::as_str))
            .or(fallback_r_style);
        let mut resolved = if session.pending_run_props().is_some() {
            cascade.resolve_run_with_props(
                &paragraph_style.default_run_style,
                pending_r_style,
                pending,
            )
        } else if run_opt.is_some() {
            cascade.resolve_run(
                &paragraph_style.default_run_style,
                fallback_r_style,
                fallback_rpr,
            )
        } else {
            paragraph_style.mark_run_style().clone()
        };
        if resolved.lang.is_none()
            && let Some(lang_val) = fallback_rpr
                .and_then(|rpr| find_wml_child(rpr, "lang"))
                .and_then(|el| el.wml_attr("val"))
        {
            resolved.lang = Some(Arc::from(lang_val));
        }
        if let Some(ot) = session.pending_run_opentype() {
            resolved.set_opentype(merge_opentype_settings(resolved.opentype(), ot));
        }
        if let Some(vars) = session.pending_run_variations() {
            let next = (!vars.is_empty()).then(|| Arc::from(vars));
            resolved.set_variations(next);
        }
        return resolved;
    }

    if run_opt.is_some() {
        return cascade.resolve_run(
            &paragraph_style.default_run_style,
            fallback_r_style,
            fallback_rpr,
        );
    }

    paragraph_style.mark_run_style().clone()
}

pub(super) fn merge_opentype_settings(
    mut base: OpenTypeFeatureSettings,
    overlay: &OpenTypeFeatureSettings,
) -> OpenTypeFeatureSettings {
    if overlay.ligatures.is_some() {
        base.ligatures = overlay.ligatures;
    }
    if overlay.num_form != OpenTypeNumForm::Default {
        base.num_form = overlay.num_form;
    }
    if overlay.num_spacing != OpenTypeNumSpacing::Default {
        base.num_spacing = overlay.num_spacing;
    }
    if overlay.contextual_alternates.is_some() {
        base.contextual_alternates = overlay.contextual_alternates;
    }
    if overlay.stylistic_sets != 0 {
        base.stylistic_sets |= overlay.stylistic_sets;
    }
    base.sanitized()
}

/// Resolves effective paragraph & run cascade formatting using a pre-built [`StyleCascade`].
#[must_use]
pub(crate) fn resolve_caret_formatting_with_cascade(
    session: &EditorSession,
    cascade: &StyleCascade,
) -> CaretResolvedFormatting {
    let pkg = session.package();
    let caret: CaretPosition = session.selection().focus();
    let story = session.selection().story();

    let para_opt =
        story_part_ref(pkg, story).and_then(|part| find_element_in_part(part, caret.paragraph_id));
    let ppr_opt = para_opt.and_then(|p| find_wml_child(p, "pPr"));
    let p_style_id = ppr_opt
        .and_then(|ppr| find_wml_child(ppr, "pStyle"))
        .and_then(|el| el.wml_attr("val"));

    let paragraph_style = cascade.resolve_paragraph(p_style_id, ppr_opt, None);
    let run_opt = para_opt.and_then(|p| active_run_at_caret(p, caret.utf16_offset));
    let run_style =
        resolve_effective_caret_run_style(session, cascade, &paragraph_style, ppr_opt, run_opt);
    let font_family = run_style
        .font_family
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Calibri")
        .to_owned();
    let font_size_pt = if run_style.font_size_pt > 0.0 {
        run_style.font_size_pt
    } else {
        11.0
    };
    let proofing_lang = run_style.lang.as_deref().map(str::to_owned);

    CaretResolvedFormatting {
        font_family,
        font_size_pt,
        proofing_lang,
        paragraph_style,
        run_style,
    }
}

/// Resolves effective paragraph & run cascade formatting at the active caret (`StatusBar` & `Font` pickers).
#[must_use]
pub fn resolve_caret_formatting(session: &EditorSession) -> CaretResolvedFormatting {
    let pkg = session.package();
    let theme = ThemeCatalog::from_package(pkg);
    let compat = CompatibilityProfile::from_package(pkg);
    let cascade = StyleCascade::from_package(pkg, &theme, &compat);
    resolve_caret_formatting_with_cascade(session, &cascade)
}

// Display bounds are logical pixels. Compare the physical pixel count so
// rotating a monitor or resizing the window cannot change the threshold.
pub(super) fn above_full_hd(width: f32, height: f32, scale: f32) -> bool {
    let w = (width * scale).round();
    let h = (height * scale).round();
    scale > 0.0 && w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 && w * h > 1920.0 * 1080.0
}

pub(in super::super) fn enlarge_for_display(window: &Window, cx: &App) -> bool {
    window.display(cx).is_some_and(|display| {
        let size = display.bounds().size;
        above_full_hd(size.width.into(), size.height.into(), window.scale_factor())
    })
}

/// Renders the bottom Status Bar with RTL-aware layout (`Page X of Y`, Word Count, Language, Mode, Zoom).
#[must_use]
pub fn render_status_bar(props: &StatusBarRenderProps<'_>, cx: &App) -> AnyElement {
    let locale: Locale = props.state.session.locale();
    let cat = catalog(locale);
    let wc_slot =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "tools.wordCount");
    let lang_slot =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "tools.language");
    let mode_slot = HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        "view.chrome_mode",
    );

    let on_page = Rc::clone(&props.on_click_page);
    let on_wc = Rc::clone(&props.on_slot);
    let on_lang = Rc::clone(&props.on_slot);
    let on_mode = Rc::clone(&props.on_slot);

    let left_cluster = h_flex()
        .flex_row_dir(cx)
        .flex_none()
        .gap_2()
        .items_center()
        .child(
            Button::new("status-bar-page-btn")
                .label(props.model.page_label.clone())
                .with_size(props.button_size())
                .ghost()
                .tooltip(cat.translate("editor.documentViewport"))
                .on_click(move |_, window, cx| on_page(window, cx)),
        )
        .child(
            Button::new("status-bar-word-count-btn")
                .label(props.model.word_count_label.clone())
                .with_size(props.button_size())
                .ghost()
                .disabled(!wc_slot.enabled)
                .tooltip(if wc_slot.enabled {
                    cat.translate("desktop.wordCountTitle")
                } else {
                    wc_slot.disabled_reason
                })
                .on_click(move |_, window, cx| on_wc("tools.wordCount", None, window, cx)),
        )
        .when(
            props
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::MultiLanguage),
            |row| {
                row.child(
                    Button::new("status-bar-language-btn")
                        .icon(lucide_15_icon(IconName::Globe))
                        .label(props.model.language_label.clone())
                        .with_size(props.button_size())
                        .ghost()
                        .disabled(!lang_slot.enabled)
                        .tooltip(if lang_slot.enabled {
                            cat.translate("proofing.language")
                        } else {
                            lang_slot.disabled_reason
                        })
                        .on_click(move |_, window, cx| on_lang("tools.language", None, window, cx)),
                )
            },
        )
        .when(
            props.model.track_revisions
                && props
                    .state
                    .chrome
                    .feature_visibility
                    .is_enabled(FeatureGroup::Reviewing),
            |row| row.child(render_track_changes_indicator(props)),
        )
        .when(!props.model.edition_badges.is_empty(), |mut row| {
            for badge in &props.model.edition_badges {
                let on_ed = Rc::clone(&props.on_edition_action);
                let action_id = badge.action_id.clone();
                let mut btn = Button::new(gpui_kit::SharedString::from(format!(
                    "status-bar-edition-{}",
                    badge.id
                )))
                .label(badge.label.clone())
                .with_size(props.button_size())
                .ghost()
                .tooltip(badge.tooltip.clone());
                if let Some(aid) = action_id {
                    btn = btn.on_click(move |_, window, cx| on_ed(aid.clone(), window, cx));
                } else {
                    btn = btn.disabled(true);
                }
                row = row.child(btn);
            }
            row
        });

    let right_cluster = h_flex()
        .flex_row_dir(cx)
        .flex_none()
        .gap_1p5()
        .items_center()
        .child(render_status_bar_view_switcher(props, cat, cx))
        .child(
            Button::new("status-bar-chrome-mode-btn")
                .label(props.model.chrome_mode_label.clone())
                .with_size(props.button_size())
                .outline()
                .disabled(!mode_slot.enabled)
                .tooltip(cat.translate("desktop.chromeModeToggle"))
                .on_click(move |_, window, cx| on_mode("view.chrome_mode", None, window, cx)),
        )
        .child(render_status_bar_zoom_controls(props, cat, cx));

    let status_bar_label: gpui_kit::SharedString = cat.translate("a11y.landmarkStatusBar").into();
    h_flex()
        .id("rocx-status-bar")
        .relative()
        .role(Role::Status)
        .aria_label(status_bar_label.clone())
        .when_some(props.focus_handle, |el, fh| el.track_focus(fh))
        .flex_none()
        .w_full()
        .flex_row_dir(cx)
        .justify_between()
        .items_center()
        .px_3()
        .overflow_x_scroll()
        // The regular content is 1.25 rem plus 0.5 rem of vertical padding.
        // Leave the separator at one pixel at either size.
        .when_else(
            props.enlarged,
            |bar| bar.py(gpui_kit::rems(0.3125)),
            |bar| bar.py_1(),
        )
        .border_t_1()
        .border_color(props.tokens.ribbon_border)
        .bg(props.tokens.status_bar_bg)
        .child(left_cluster)
        .child(right_cluster)
        .when_some(props.help_registry, |el, reg| {
            let reg = reg.clone();
            el.child(
                canvas(
                    move |bounds, _, _| {
                        reg.record(
                            bounds,
                            HelpTarget::StatusBar,
                            HELP_PRIORITY_CONTAINER,
                            status_bar_label.clone(),
                        );
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0()
                .size_full(),
            )
        })
        .into_any_element()
}

pub(super) fn lucide_15_icon(icon: IconName) -> Icon {
    Icon::default().path(lucide_icon_15px_path(icon))
}

pub(super) fn slot_button_tooltip(
    state: &rocx_commands::SlotState,
    enabled_label: String,
) -> String {
    if state.enabled {
        enabled_label
    } else {
        state.disabled_reason.clone()
    }
}

pub(super) fn render_status_bar_slot_icon_btn(
    props: &StatusBarRenderProps<'_>,
    btn_id: &'static str,
    slot_id: &'static str,
    tooltip_label: String,
) -> AnyElement {
    let slot = HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, slot_id);
    let on_slot = Rc::clone(&props.on_slot);
    Button::new(btn_id)
        .icon(lucide_15_icon(slot_icon(slot_id)))
        .with_size(props.button_size())
        .compact()
        .selected(slot.active)
        .when(slot.active, |b| b.primary())
        .when(!slot.active, |b| b.ghost())
        .disabled(!slot.enabled)
        .tooltip(slot_button_tooltip(&slot, tooltip_label))
        .on_click(move |_, window, cx| on_slot(slot_id, None, window, cx))
        .into_any_element()
}

pub(super) fn render_status_bar_view_switcher(
    props: &StatusBarRenderProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .gap_0p5()
        .items_center()
        .child(render_status_bar_slot_icon_btn(
            props,
            "status-bar-view-read-mode-btn",
            "view.readMode",
            cat.translate("view.readMode"),
        ))
        .child(render_status_bar_slot_icon_btn(
            props,
            "status-bar-view-print-layout-btn",
            "view.printLayout",
            cat.translate("view.printLayout"),
        ))
        .child(render_status_bar_slot_icon_btn(
            props,
            "status-bar-view-web-layout-btn",
            "view.webLayout",
            cat.translate("view.webLayout"),
        ))
        .child(render_status_bar_slot_icon_btn(
            props,
            "status-bar-spread-single-btn",
            "view.singlePage",
            cat.translate("view.singlePage"),
        ))
        .child(render_status_bar_slot_icon_btn(
            props,
            "status-bar-spread-multi-btn",
            "view.multiPage",
            cat.translate("view.multiPage"),
        ))
        .when(
            props
                .state
                .chrome
                .feature_visibility
                .is_enabled(FeatureGroup::LargeDocuments),
            |row| {
                row.child(render_status_bar_slot_icon_btn(
                    props,
                    "status-bar-spread-book-btn",
                    "view.bookView",
                    cat.translate("view.bookView"),
                ))
            },
        )
        .child(render_status_bar_slot_icon_btn(
            props,
            "status-bar-dark-canvas-btn",
            "view.darkCanvas",
            cat.translate("view.darkCanvas"),
        ))
        .into_any_element()
}

pub(super) fn render_status_bar_zoom_controls(
    props: &StatusBarRenderProps<'_>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let fit_width_slot = HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        "view.zoom_fit_width",
    );
    let fit_page_slot = HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        "view.zoom_fit_page",
    );
    let zoom_out_slot =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "view.zoom_out");
    let zoom_in_slot =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "view.zoom_in");
    let zoom_slot =
        HostChromeRouter::slot_state(&props.state.session, &props.state.chrome, "view.zoom");

    let on_fit_w = Rc::clone(&props.on_slot);
    let on_fit_p = Rc::clone(&props.on_slot);
    let on_zout = Rc::clone(&props.on_slot);
    let on_zin = Rc::clone(&props.on_slot);

    h_flex()
        .flex_row_dir(cx)
        .gap_1()
        .items_center()
        .child(
            Button::new("status-bar-zoom-fit-width-btn")
                .icon(lucide_15_icon(IconName::MoveHorizontal))
                .with_size(props.button_size())
                .ghost()
                .compact()
                .disabled(!fit_width_slot.enabled)
                .tooltip(slot_button_tooltip(
                    &fit_width_slot,
                    cat.translate("zoom.fitWidth"),
                ))
                .on_click(move |_, window, cx| on_fit_w("view.zoom_fit_width", None, window, cx)),
        )
        .child(
            Button::new("status-bar-zoom-fit-page-btn")
                .icon(lucide_15_icon(IconName::Maximize2))
                .with_size(props.button_size())
                .ghost()
                .compact()
                .disabled(!fit_page_slot.enabled)
                .tooltip(slot_button_tooltip(
                    &fit_page_slot,
                    cat.translate("zoom.fitPage"),
                ))
                .on_click(move |_, window, cx| on_fit_p("view.zoom_fit_page", None, window, cx)),
        )
        .child(
            Button::new("status-bar-zoom-out-btn")
                .icon(lucide_15_icon(IconName::ZoomOut))
                .with_size(props.button_size())
                .ghost()
                .compact()
                .disabled(!zoom_out_slot.enabled)
                .tooltip(slot_button_tooltip(
                    &zoom_out_slot,
                    cat.translate("zoom.zoomOut"),
                ))
                .on_click(move |_, window, cx| on_zout("view.zoom_out", None, window, cx)),
        )
        .child(
            div().w(px(108.0)).child(
                Slider::new(props.zoom_slider)
                    .horizontal()
                    .disabled(!zoom_slot.enabled),
            ),
        )
        .child(
            Button::new("status-bar-zoom-in-btn")
                .icon(lucide_15_icon(IconName::ZoomIn))
                .with_size(props.button_size())
                .ghost()
                .compact()
                .disabled(!zoom_in_slot.enabled)
                .tooltip(slot_button_tooltip(
                    &zoom_in_slot,
                    cat.translate("zoom.zoomIn"),
                ))
                .on_click(move |_, window, cx| on_zin("view.zoom_in", None, window, cx)),
        )
        .child(render_zoom_preset_dropdown(props, cat, zoom_slot.enabled))
        .into_any_element()
}

pub(super) fn render_zoom_preset_dropdown(
    props: &StatusBarRenderProps<'_>,
    cat: &Catalog,
    enabled: bool,
) -> AnyElement {
    let current_zoom = props.state.session.zoom();
    let on_preset = Rc::clone(&props.on_slot);
    let fit_width_label = cat.translate("zoom.fitWidth");
    let fit_page_label = cat.translate("zoom.fitPage");
    let optimal_label = cat.translate("zoom.optimal");

    let btn = Button::new("status-bar-zoom-pct-btn")
        .label(props.model.zoom_label.clone())
        .icon(lucide_15_icon(IconName::ChevronDown))
        .with_size(props.button_size())
        .ghost()
        .disabled(!enabled)
        .tooltip(format!(
            "{} — {}",
            props.model.zoom_aria_label,
            cat.translate("zoom.presets")
        ));

    if !enabled {
        return btn.into_any_element();
    }

    btn.dropdown_menu_with_anchor(Anchor::BottomRight, move |mut menu: PopupMenu, _, _| {
        for (factor, lbl) in zoom_presets() {
            let checked = ((factor - current_zoom).abs() * 100.0) < 0.5;
            let d = Rc::clone(&on_preset);
            let val = json!(*factor);
            menu = menu.item(
                PopupMenuItem::new((*lbl).to_owned())
                    .checked(checked)
                    .on_click(move |_, window, cx| {
                        d("view.zoom", Some(val.clone()), window, cx);
                    }),
            );
        }
        let d_fw = Rc::clone(&on_preset);
        let d_fp = Rc::clone(&on_preset);
        let d_opt = Rc::clone(&on_preset);
        menu.separator()
            .item(
                PopupMenuItem::new(fit_width_label.clone()).on_click(move |_, window, cx| {
                    d_fw("view.zoom_fit_width", None, window, cx);
                }),
            )
            .item(
                PopupMenuItem::new(fit_page_label.clone()).on_click(move |_, window, cx| {
                    d_fp("view.zoom_fit_page", None, window, cx);
                }),
            )
            .item(
                PopupMenuItem::new(optimal_label.clone()).on_click(move |_, window, cx| {
                    d_opt("view.zoom_optimal", None, window, cx);
                }),
            )
    })
    .into_any_element()
}

pub(super) fn render_track_changes_indicator(props: &StatusBarRenderProps<'_>) -> AnyElement {
    let tc_slot = HostChromeRouter::slot_state(
        &props.state.session,
        &props.state.chrome,
        "review.track_changes",
    );
    let on_tc = Rc::clone(&props.on_slot);
    let tip = if tc_slot.enabled {
        props.model.track_changes_label.clone()
    } else {
        tc_slot.disabled_reason
    };
    Button::new("status-bar-track-changes-btn")
        .icon(lucide_15_icon(IconName::FilePenLine))
        .label(props.model.track_changes_label.clone())
        .with_size(props.button_size())
        .outline()
        .selected(true)
        .disabled(!tc_slot.enabled)
        .tooltip(tip)
        .on_click(move |_, window, cx| {
            on_tc("review.track_changes", None, window, cx);
        })
        .into_any_element()
}
