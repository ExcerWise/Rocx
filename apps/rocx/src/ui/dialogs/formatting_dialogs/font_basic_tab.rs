use super::*;

pub(super) const fn barcode_default_payload(sym: BarcodeSymbology) -> &'static str {
    match sym {
        BarcodeSymbology::QrCode => "https://github.com/Hefaistos68/rocx",
        BarcodeSymbology::Code128 => "ROCX-123456",
        BarcodeSymbology::Ean13 => "4006381333931",
        BarcodeSymbology::Code39 => "ROCX-1234",
    }
}

pub(super) const fn barcode_default_emu(sym: BarcodeSymbology) -> (i64, i64) {
    match sym {
        BarcodeSymbology::QrCode => (DEFAULT_BARCODE_WIDTH_EMU, DEFAULT_BARCODE_HEIGHT_EMU),
        BarcodeSymbology::Code128 | BarcodeSymbology::Ean13 | BarcodeSymbology::Code39 => (
            DEFAULT_LINEAR_BARCODE_WIDTH_EMU,
            DEFAULT_LINEAR_BARCODE_HEIGHT_EMU,
        ),
    }
}

pub(super) fn sample_index_preview_entries() -> Vec<CollectedIndexEntry> {
    let mk = |text: &str, main: &str, sub: Option<&str>, page: usize| CollectedIndexEntry {
        text: text.to_owned(),
        main_entry: main.to_owned(),
        sub_entry: sub.map(ToOwned::to_owned),
        sub_sub_entry: None,
        cross_ref_text: None,
        range_bookmark: None,
        bold_page: false,
        italic_page: false,
        entry_type: None,
        page_index: page.saturating_sub(1),
        page_number: page.to_string(),
        paragraph_id: NodeId(0),
    };
    vec![
        mk("Alpha", "Alpha", None, 1),
        mk("Alpha:Syntax", "Alpha", Some("Syntax"), 2),
        mk("Compiler", "Compiler", None, 3),
        mk("Compiler", "Compiler", None, 4),
        mk("Compiler", "Compiler", None, 5),
    ]
}

pub(super) fn is_bib_lifecycle_protected(pkg: &OoxmlPackage) -> bool {
    if read_tracking_settings(pkg).track_revisions {
        return true;
    }
    let prot = read_document_protection(pkg);
    prot.enforced && prot.edit != DocumentProtectionEdit::None
}

pub(crate) fn bib_source_type_label(ty: BibSourceType, cat: &Catalog) -> String {
    let key = match ty {
        BibSourceType::Book => "dialogs.manageSources.typeBook",
        BibSourceType::JournalArticle => "dialogs.manageSources.typeJournal",
        BibSourceType::ConferenceProceedings => "dialogs.manageSources.typeConference",
        BibSourceType::Report => "dialogs.manageSources.typeReport",
        BibSourceType::InternetSite => "dialogs.manageSources.typeWebsite",
        BibSourceType::BookSection => "dialogs.manageSources.typeBookSection",
        BibSourceType::ArticleInAPeriodical => "dialogs.manageSources.typePeriodical",
        BibSourceType::Misc => "dialogs.manageSources.typeMisc",
        BibSourceType::SoundRecording => "dialogs.manageSources.typeSoundRecording",
        BibSourceType::Performance => "dialogs.manageSources.typePerformance",
        BibSourceType::Art => "dialogs.manageSources.typeArt",
        BibSourceType::DocumentFromInternetSite => "dialogs.manageSources.typeDocumentFromWebsite",
        BibSourceType::Film => "dialogs.manageSources.typeFilm",
        BibSourceType::Interview => "dialogs.manageSources.typeInterview",
        BibSourceType::Patent => "dialogs.manageSources.typePatent",
        BibSourceType::ElectronicSource => "dialogs.manageSources.typeElectronicSource",
        BibSourceType::Case => "dialogs.manageSources.typeCase",
    };
    cat.translate(key)
}

pub(super) fn source_matches_query(src: &BibSource, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    if src.tag.to_ascii_lowercase().contains(query_lower)
        || src.title.to_lowercase().contains(query_lower)
        || src.year.to_ascii_lowercase().contains(query_lower)
        || src.journal_name.to_lowercase().contains(query_lower)
        || src.publisher.to_lowercase().contains(query_lower)
    {
        return true;
    }
    src.authors.iter().any(|a| {
        a.first.to_lowercase().contains(query_lower)
            || a.middle.to_lowercase().contains(query_lower)
            || a.last.to_lowercase().contains(query_lower)
            || a.corporate
                .as_deref()
                .is_some_and(|c| c.to_lowercase().contains(query_lower))
    })
}

pub(super) fn format_source_summary(src: &BibSource) -> String {
    let author = src
        .authors
        .first()
        .map(|a| {
            a.corporate
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .map_or_else(
                    || {
                        let last = a.last.trim();
                        if last.is_empty() {
                            a.first.trim().to_owned()
                        } else {
                            last.to_owned()
                        }
                    },
                    ToOwned::to_owned,
                )
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Anon".to_owned());
    let year = if src.year.trim().is_empty() {
        "n.d."
    } else {
        src.year.trim()
    };
    let title = if src.title.trim().is_empty() {
        src.tag.as_str()
    } else {
        src.title.trim()
    };
    format!("[{}] {author} ({year}) — {title}", src.tag)
}

pub(crate) fn apply_manage_sources_input(
    st: &mut ManageSourcesDialogState,
    key: &str,
    val: String,
) {
    match key {
        "bib.search" => st.search_query = val,
        "bib.tag" => st.tag = val,
        "bib.title" => st.title = val,
        "bib.first" => st.author_first = val,
        "bib.middle" => st.author_middle = val,
        "bib.last" => st.author_last = val,
        "bib.corporate" => st.corporate_author = val,
        "bib.year" => st.year = val,
        "bib.publisher" => st.publisher = val,
        "bib.city" => st.city = val,
        "bib.journal" => st.journal_name = val,
        "bib.volume" => st.volume = val,
        "bib.issue" => st.issue = val,
        "bib.pages" => st.pages = val,
        "bib.url" => st.url = val,
        "bib.doi" => st.doi = val,
        "bib.access_date" => st.access_date = val,
        _ => return,
    }
    st.validation_error = None;
}

pub(super) fn find_direct_body_block_for_node(
    pkg: &OoxmlPackage,
    target_id: NodeId,
) -> Option<NodeId> {
    let body = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Body || e.is_wml("body"))?;
    for child in &body.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("sectPr") {
            break;
        }
        if ce.id == target_id || element_subtree_contains_node(ce, target_id, 0) {
            return Some(ce.id);
        }
    }
    None
}

pub(super) fn element_subtree_contains_node(
    elem: &OoxmlElement,
    target: NodeId,
    depth: usize,
) -> bool {
    if elem.id == target {
        return true;
    }
    if depth >= 32 {
        return false;
    }
    for child in &elem.children {
        match child {
            OoxmlNode::Element(ce) if element_subtree_contains_node(ce, target, depth + 1) => {
                return true;
            }
            OoxmlNode::Text(t) if t.id == target => return true,
            _ => {}
        }
    }
    false
}

pub(super) fn strip_win_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    if let Some(stripped) = raw.strip_prefix(r"\\?\") {
        PathBuf::from(stripped)
    } else {
        path.to_path_buf()
    }
}

pub(super) fn canonical_or_normalized(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return strip_win_verbatim_prefix(&canon);
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
        && let Some(name) = path.file_name()
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return strip_win_verbatim_prefix(&canon_parent).join(name);
    }
    strip_win_verbatim_prefix(path)
}

pub(super) fn compute_relative_subdoc_path(base_dir: &Path, target: &Path) -> Option<String> {
    use std::path::Component;
    let base_comps: Vec<Component<'_>> = base_dir.components().collect();
    let target_comps: Vec<Component<'_>> = target.components().collect();
    let mut common = 0usize;
    while common < base_comps.len()
        && common < target_comps.len()
        && base_comps[common] == target_comps[common]
    {
        common += 1;
    }
    let has_shared_normal = base_comps[..common]
        .iter()
        .any(|c| matches!(c, Component::Normal(_)));
    if !has_shared_normal {
        return None;
    }
    let mut parts: Vec<String> = Vec::new();
    for comp in &base_comps[common..] {
        if matches!(comp, Component::Normal(_)) {
            parts.push("..".to_owned());
        }
    }
    for comp in &target_comps[common..] {
        if let Component::Normal(seg) = comp {
            parts.push(seg.to_string_lossy().into_owned());
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

pub(super) fn equation_slot_template(
    slot_id: &str,
) -> Option<(EquationStructureCategory, &'static str)> {
    Some(match slot_id {
        "equation.fraction" => (EquationStructureCategory::Fractions, r"\frac{a}{b}"),
        "equation.sqrt" => (EquationStructureCategory::Radicals, r"\sqrt{x}"),
        "equation.integral" => (
            EquationStructureCategory::Integrals,
            r"\int_{a}^{b} f(x)\,dx",
        ),
        "equation.sum" => (
            EquationStructureCategory::LargeOperators,
            r"\sum_{i=1}^{n} a_{i}",
        ),
        "equation.matrix" => (
            EquationStructureCategory::MatricesCases,
            r"\begin{pmatrix} a & b \\ c & d \end{pmatrix}",
        ),
        "equation.brackets" => (EquationStructureCategory::Brackets, r"\left( x \right)"),
        "equation.superscript" => (EquationStructureCategory::Scripts, r"x^{2}"),
        "equation.subscript" => (EquationStructureCategory::Scripts, r"x_{i}"),
        _ => return None,
    })
}

pub(super) fn is_valid_linear_equation_text(text: &str) -> bool {
    rocx_store::xml_util::is_valid_xml_text(text) && !text.contains(['\n', '\r'])
}

pub(super) fn equation_id_near_caret(session: &mut EditorSession) -> Option<NodeId> {
    if session.cached_layout().is_none() {
        let _ = session.ensure_layout();
    }
    let layout = session.cached_layout()?;
    let ordered = session.ordered_selection();
    let part_id = &ordered.start.part_id;
    let para_id = ordered.start.paragraph_id;
    let start_u16 = ordered.start.utf16_offset;
    let end_u16 = ordered.end.utf16_offset;
    let has_para_range = ordered.end.paragraph_id == para_id && end_u16 > start_u16;

    let find_in_layout = |strict_overlap: bool| {
        layout.pages.iter().find_map(|page| {
            crate::ui::canvas_interaction::find_inline_spacer_in_page(page, &|sp| {
                if sp.part_id != *part_id
                    || sp.paragraph_id != para_id
                    || !matches!(sp.kind, rocx_layout::InlineSpacerKind::Equation(_))
                {
                    return None;
                }
                let sp_end = sp.utf16_start.saturating_add(sp.utf16_len);
                let matched = if strict_overlap {
                    start_u16 < sp_end && end_u16 > sp.utf16_start
                } else {
                    start_u16 >= sp.utf16_start && start_u16 <= sp_end
                };
                matched.then_some(sp.node_id)
            })
        })
    };

    if has_para_range && let Some(id) = find_in_layout(true) {
        return Some(id);
    }
    find_in_layout(false)
}

pub(super) fn append_equation_snippet(buffer: &mut String, snippet: &str) {
    if buffer.trim().is_empty() {
        *buffer = snippet.to_owned();
        return;
    }
    let needs_space = !buffer
        .chars()
        .next_back()
        .is_some_and(|ch| ch.is_whitespace() || matches!(ch, '{' | '(' | '['));
    if needs_space {
        buffer.push(' ');
    }
    buffer.push_str(snippet);
}

pub(super) fn format_latex_error(err: &rocx_store::LatexError, cat: &Catalog) -> String {
    let offset_str = err.offset.to_string();
    crate::ui::dialogs::fmt_key(
        cat,
        "dialogs.equation.syntaxErrorOffset",
        &[("offset", &offset_str), ("message", &err.message)],
    )
}

pub(crate) fn apply_picked_watermark_image(
    ws: &mut AppWorkspaceView,
    path: &Path,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match ws.state.session.sandbox().resolve_read_path(path) {
        Ok(resolved) => {
            let text = resolved.to_string_lossy().into_owned();
            ws.dialog_host.watermark.picture_path = text.clone();
            ws.dialog_host.watermark.kind = "picture".to_owned();
            ws.dialog_host.watermark.validation_error = None;
            ws.dialog_host
                .set_input_text("watermark.pic_path", &text, window, cx);
        }
        Err(err) => {
            ws.dialog_host.watermark.validation_error = Some(err.to_string());
        }
    }
    cx.notify();
}

pub(crate) fn apply_picked_media_ole_file(
    ws: &mut AppWorkspaceView,
    kind: FileDialogKind,
    path: &Path,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    match ws.state.session.sandbox().resolve_read_path(path) {
        Ok(resolved) => {
            let text = resolved.to_string_lossy().into_owned();
            let leaf = resolved
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_owned();
            ws.dialog_host.media_ole.validation_error = None;
            match kind {
                FileDialogKind::OleAttachment => {
                    ws.dialog_host.media_ole.active_tab = MediaOleTab::Ole;
                    ws.dialog_host.media_ole.ole_path = text.clone();
                    if ws.dialog_host.media_ole.display_label.trim().is_empty() && !leaf.is_empty()
                    {
                        ws.dialog_host.media_ole.display_label = leaf;
                    }
                    ws.dialog_host
                        .set_input_text("media_ole.ole_path", &text, window, cx);
                }
                FileDialogKind::EmbeddedMedia => {
                    ws.dialog_host.media_ole.active_tab = MediaOleTab::Media;
                    ws.dialog_host.media_ole.media_path = text.clone();
                    if ws.dialog_host.media_ole.display_label.trim().is_empty() && !leaf.is_empty()
                    {
                        ws.dialog_host.media_ole.display_label = leaf.clone();
                        ws.dialog_host
                            .set_input_text("media_ole.label", &leaf, window, cx);
                    }
                    ws.dialog_host
                        .set_input_text("media_ole.media_path", &text, window, cx);
                }
                FileDialogKind::MediaPoster => {
                    ws.dialog_host.media_ole.poster_path = text.clone();
                    ws.dialog_host
                        .set_input_text("media_ole.poster_path", &text, window, cx);
                }
                _ => {}
            }
        }
        Err(err) => {
            ws.dialog_host.media_ole.validation_error = Some(err.to_string());
        }
    }
    cx.notify();
}

pub(super) fn validate_safe_hyperlink_str(raw: &str, cat: &Catalog) -> Result<String, String> {
    match InsertSpecialDialogsState::validate_hyperlink_url(raw, cat)? {
        Some(SafeClickLink::ExternalUrl(u)) => Ok(u),
        Some(SafeClickLink::InternalBookmark(bm)) => Ok(format!("#{bm}")),
        None => Err(cat.translate("hyperlink.unsafeScheme")),
    }
}

// --- GPUI Panel Builders ---

pub(in super::super) fn build_font_dialog(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let body = font_body(ws, weak.clone(), cat, cx, Vec::new());
    let w_ok = weak.clone();
    let w_cancel = weak;
    let footer = dialog_footer_ok_cancel(
        cat,
        cx,
        move |window, app| {
            let _ = w_ok.update(app, |view, cx| {
                let c = rocx_i18n::catalog(view.state.session.locale());
                match view.dialog_host.font.validate_and_commands(c) {
                    Ok(cmds) => apply_and_close_dialog(view, &cmds, window, cx),
                    Err(err) => {
                        view.dialog_host.font.validation_error = Some(err);
                        cx.notify();
                    }
                }
            });
        },
        move |window, app| {
            let _ = w_cancel.update(app, |view, cx| close_active_modal(view, window, cx));
        },
    );
    (body, footer)
}

pub(super) fn build_font_dialog_tabs(
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let w_font = weak.clone();
    let w_adv = weak;
    h_flex()
        .flex_row_dir(cx)
        .gap_2p5()
        .child(
            option_pill(
                "font-tab-basic",
                cat.translate("dialogs.font.fontTab"),
                st.active_tab == FontDialogTab::Font,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_font.update(app, |view, cx| {
                    view.dialog_host.font.active_tab = FontDialogTab::Font;
                    cx.notify();
                });
            }),
        )
        .child(
            option_pill(
                "font-tab-advanced",
                cat.translate("dialogs.font.advancedTab"),
                st.active_tab == FontDialogTab::AdvancedTypography,
                cx,
            )
            .on_click(move |_, _, app| {
                let _ = w_adv.update(app, |view, cx| {
                    view.dialog_host.font.active_tab = FontDialogTab::AdvancedTypography;
                    view.dialog_host
                        .font
                        .refresh_capabilities(&mut view.state.session);
                    cx.notify();
                });
            }),
        )
        .into_any_element()
}

fn family_picker(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let families = ws.font_catalog.clone();
    let current = ws.dialog_host.font.family.clone();
    let picker = weak.clone();
    let mut row = h_flex()
        .flex_row_dir(cx)
        .items_center()
        .gap_1()
        .child(input_control(&ws.dialog_host, "font.family", 150.0))
        .child(
            super::super::input_adjacent_button("font-family-menu")
                .outline()
                .tooltip(cat.translate("revisions.formattingDetails.fontFamily"))
                .child(lucide_15_icon(IconName::ChevronDown))
                .dropdown_menu(move |mut menu: PopupMenu, _, _| {
                    menu = menu.scrollable(true).max_h(px(280.0));
                    for family in families.iter() {
                        let pick = picker.clone();
                        let name = family.clone();
                        menu = menu.item(
                            PopupMenuItem::new(name.clone())
                                .checked(current.eq_ignore_ascii_case(family))
                                .on_click(move |_, window, app| {
                                    let _ = pick.update(app, |view, cx| {
                                        super::super::font_viewer::choose_family(
                                            view, &name, window, cx,
                                        )
                                    });
                                }),
                        );
                    }
                    menu
                }),
        );
    if ws.state.chrome.active_dialog == ActiveDialog::Font
        && ws
            .state
            .chrome
            .feature_visibility
            .is_dialog_visible(ActiveDialog::FontViewer)
    {
        row = row.child(
            super::super::input_adjacent_button("font-viewer-toggle")
                .outline()
                .tooltip(cat.translate("fontViewer.title"))
                .child(
                    div()
                        .relative()
                        .size(px(19.0))
                        .child(
                            div()
                                .absolute()
                                .bottom_0()
                                .left_0()
                                .text_xs()
                                .font_weight(FontWeight::BOLD)
                                .child("A"),
                        )
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .right_0()
                                .child(lucide_15_icon(IconName::Search)),
                        ),
                )
                .on_click(move |_, window, app| {
                    let _ = weak.update(app, |view, cx| {
                        let open = !view.dialog_host.font.viewer_open;
                        if open {
                            super::super::prepare_dialog_state::prepare_viewer(view, window, cx);
                        }
                        view.dialog_host.font.viewer_open = open;
                        cx.notify();
                    });
                }),
        );
    }
    row.into_any_element()
}

pub(super) fn build_font_basic_tab_for_target(
    target: FontEditorTarget,
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let host = &ws.dialog_host;
    let st = target.state(host);
    let (fam_key, size_key, ls_key, pos_key, color_key) = target.keys();
    let fam_col = v_flex()
        .gap_2()
        .child(section_heading(
            cat.translate("revisions.formattingDetails.fontFamily"),
            cx,
        ))
        .child(if target == FontEditorTarget::FontDialog {
            family_picker(ws, weak.clone(), cat, cx)
        } else {
            input_control(host, fam_key, 210.0)
        })
        .into_any_element();
    let sz_col = v_flex()
        .gap_2()
        .child(section_heading(
            cat.translate("revisions.formattingDetails.fontSize"),
            cx,
        ))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: size_key,
                kind: StepperValueKind::FontSizePt,
                system: ws.state.measurement_system,
                width_px: 148.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_grid_pair(fam_col, sz_col, cx));
    if target == FontEditorTarget::FontDialog && st.viewer_open {
        body.push(
            v_flex()
                .w_full()
                .h(px(248.0))
                .gap_2()
                .child(section_heading(cat.translate("fontViewer.title"), cx))
                .children(super::super::font_viewer::viewer_body(
                    ws,
                    weak.clone(),
                    cat,
                    cx,
                ))
                .into_any_element(),
        );
    }

    body.push(build_font_toggle_row(target, st, weak.clone(), cat, cx));
    body.push(build_font_effects_row(target, st, weak.clone(), cat, cx));

    let pt_fine_kind = StepperValueKind::LengthInUnit {
        unit: LengthUnit::Pt,
        step_pt: 0.5,
        min_pt: -1584.0,
        max_pt: 1584.0,
    };
    let ls_col = v_flex()
        .gap_2()
        .child(section_heading(
            cat.translate("dialogs.font.letterSpacing"),
            cx,
        ))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: ls_key,
                kind: pt_fine_kind,
                system: ws.state.measurement_system,
                width_px: 148.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    let pos_col = v_flex()
        .gap_2()
        .child(section_heading(cat.translate("dialogs.font.position"), cx))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: pos_key,
                kind: pt_fine_kind,
                system: ws.state.measurement_system,
                width_px: 148.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_grid_pair(ls_col, pos_col, cx));

    let ul_row = build_underline_selector(target, st, weak.clone(), cat, cx);
    body.push(form_row(
        cat.translate("formattingBar.underline"),
        ul_row,
        cx,
    ));

    let w_sel_font = weak.clone();
    let w_more_font = weak.clone();
    let cur_font_color = st.color_hex.clone();
    let color_row = h_flex()
        .flex_row_dir(cx)
        .gap_2()
        .items_center()
        .child(render_dialog_color_selector(
            target.color_selector_id(),
            &st.color_hex,
            text_color_swatches(),
            cat,
            move |hex, window, app| {
                let _ = w_sel_font.update(app, |view, cx| {
                    target.update_font(view, |f| f.color_hex = hex.clone());
                    view.dialog_host.set_input_text(color_key, &hex, window, cx);
                    cx.notify();
                });
            },
            move |window, app| {
                let initial = cur_font_color.clone();
                let _ = w_more_font.update(app, |view, cx| {
                    let ret = view.state.chrome.active_dialog;
                    view.dialog_host.pending_preserve_dialog = Some(ret);
                    view.open_color_picker_dialog(
                        ColorPickerTarget::DialogField {
                            return_dialog: ret,
                            field_key: color_key,
                        },
                        Some(initial),
                        window,
                        cx,
                    );
                });
            },
            cx,
        ))
        .child(input_control(host, color_key, 98.0))
        .into_any_element();
    body.push(form_row(
        cat.translate("formattingBar.fontColor"),
        color_row,
        cx,
    ));

    let w_clear = weak;
    body.push(render_checkbox_line(
        target.clear_fmt_id(),
        cat.translate("formattingBar.clearFormatting"),
        st.clear_formatting,
        move |checked, _, app| {
            let _ = w_clear.update(app, |view, cx| {
                target.update_font(view, |f| f.clear_formatting = *checked);
                cx.notify();
            });
        },
    ));
}

pub(super) fn build_font_advanced_typography_tab(
    host: &super::super::DialogHost,
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    ws: &AppWorkspaceView,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let scale_col = v_flex()
        .gap_2()
        .child(section_heading(cat.translate("dialogs.font.charScale"), cx))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "font.char_scale",
                kind: StepperValueKind::Percent {
                    step: 5.0,
                    min: 1.0,
                    max: 600.0,
                },
                system: ws.state.measurement_system,
                width_px: 148.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    let kern_col = v_flex()
        .gap_2()
        .child(section_heading(
            cat.translate("dialogs.font.kerningThreshold"),
            cx,
        ))
        .child(render_numeric_stepper(
            host,
            weak.clone(),
            NumericStepperConfig {
                key: "font.kerning_min",
                kind: StepperValueKind::LengthInUnit {
                    unit: LengthUnit::Pt,
                    step_pt: 0.5,
                    min_pt: 0.0,
                    max_pt: 1638.0,
                },
                system: ws.state.measurement_system,
                width_px: 148.0,
                cat,
            },
            cx,
        ))
        .into_any_element();
    body.push(form_grid_pair(scale_col, kern_col, cx));

    body.push(section_heading(
        cat.translate("dialogs.font.openTypeFeatures"),
        cx,
    ));
    build_font_opentype_selectors(st, weak.clone(), cat, cx, body);
    body.push(build_font_stylistic_sets_grid(st, weak.clone(), cat, cx));

    body.push(section_heading(
        cat.translate("dialogs.font.variableAxes"),
        cx,
    ));
    build_font_variable_axes_section(st, weak, cat, cx, body);
}

pub(super) fn build_font_opentype_selectors(
    st: &FontDialogState,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    body: &mut Vec<AnyElement>,
) {
    let lig_opts = [
        (None, cat.translate("dialogs.font.optionDefault")),
        (
            Some(OpenTypeLigatures::None),
            cat.translate("dialogs.font.ligaturesNone"),
        ),
        (
            Some(OpenTypeLigatures::Standard),
            cat.translate("dialogs.font.ligaturesStandard"),
        ),
        (
            Some(OpenTypeLigatures::StandardContextual),
            cat.translate("dialogs.font.ligaturesStandardContextual"),
        ),
        (
            Some(OpenTypeLigatures::Historical),
            cat.translate("dialogs.font.ligaturesHistorical"),
        ),
        (
            Some(OpenTypeLigatures::Discretional),
            cat.translate("dialogs.font.ligaturesDiscretional"),
        ),
        (
            Some(OpenTypeLigatures::All),
            cat.translate("dialogs.font.ligaturesAll"),
        ),
    ];
    let w_lig = weak.clone();
    body.push(form_row(
        cat.translate("dialogs.font.ligatures"),
        render_dropdown_selector(
            "font-lig-dd",
            &lig_opts,
            st.ligatures,
            210.0,
            move |val, _, app| {
                let _ = w_lig.update(app, |view, cx| {
                    view.dialog_host.font.ligatures = val;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let nf_opts = [
        (
            OpenTypeNumForm::Default,
            cat.translate("dialogs.font.optionDefault"),
        ),
        (
            OpenTypeNumForm::Lining,
            cat.translate("dialogs.font.numFormLining"),
        ),
        (
            OpenTypeNumForm::OldStyle,
            cat.translate("dialogs.font.numFormOldStyle"),
        ),
    ];
    let w_nf = weak.clone();
    body.push(form_row(
        cat.translate("dialogs.font.numberForm"),
        render_radio_selector(
            "font-nf-radio",
            &nf_opts,
            st.num_form,
            true,
            move |val, _, app| {
                let _ = w_nf.update(app, |view, cx| {
                    view.dialog_host.font.num_form = val;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let ns_opts = [
        (
            OpenTypeNumSpacing::Default,
            cat.translate("dialogs.font.optionDefault"),
        ),
        (
            OpenTypeNumSpacing::Proportional,
            cat.translate("dialogs.font.numSpacingProportional"),
        ),
        (
            OpenTypeNumSpacing::Tabular,
            cat.translate("dialogs.font.numSpacingTabular"),
        ),
    ];
    let w_ns = weak.clone();
    body.push(form_row(
        cat.translate("dialogs.font.numberSpacing"),
        render_radio_selector(
            "font-ns-radio",
            &ns_opts,
            st.num_spacing,
            true,
            move |val, _, app| {
                let _ = w_ns.update(app, |view, cx| {
                    view.dialog_host.font.num_spacing = val;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));

    let calt_opts = [
        (None, cat.translate("dialogs.font.optionDefault")),
        (Some(true), cat.translate("dialogs.font.optionOn")),
        (Some(false), cat.translate("dialogs.font.optionOff")),
    ];
    let w_calt = weak;
    body.push(form_row(
        cat.translate("dialogs.font.contextualAlternates"),
        render_radio_selector(
            "font-calt-radio",
            &calt_opts,
            st.contextual_alternates,
            true,
            move |val, _, app| {
                let _ = w_calt.update(app, |view, cx| {
                    view.dialog_host.font.contextual_alternates = val;
                    cx.notify();
                });
            },
            cx,
        ),
        cx,
    ));
}

pub(in super::super) fn font_body(
    ws: &AppWorkspaceView,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    extras: Vec<AnyElement>,
) -> Vec<AnyElement> {
    let st = &ws.dialog_host.font;
    let host = &ws.dialog_host;
    let mut body = Vec::new();
    body.extend(error_banner(st.validation_error.as_deref(), cx));
    body.push(build_font_dialog_tabs(st, weak.clone(), cat, cx));

    let mut tab_body = Vec::new();
    match st.active_tab {
        FontDialogTab::Font => build_font_basic_tab_for_target(
            FontEditorTarget::FontDialog,
            ws,
            weak.clone(),
            cat,
            cx,
            &mut tab_body,
        ),
        FontDialogTab::AdvancedTypography => {
            build_font_advanced_typography_tab(host, st, weak.clone(), ws, cat, cx, &mut tab_body);
        }
    }
    tab_body.extend(extras);
    body.push(scrollable_tab_panel("font-tab-scroll", tab_body));
    body.push(render_font_live_preview(
        ws.state.session.fonts_arc(),
        st,
        cat,
        cx,
    ));

    body
}
