use super::*;

/// Builds the footer-left `"Format ▾"` button with the 8 Word-parity style formatting items.
pub(in super::super) fn build_format_menu_button(
    target: StyleEditorHostKind,
    kind: StyleKind,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> AnyElement {
    let pfx = target.id_prefix();
    let label = cat.translate("stylesDialog.formatMenu");
    let menu_items: Vec<(StyleSubEditor, String, bool)> = StyleSubEditor::ALL
        .iter()
        .map(|&item| {
            let disabled = item.is_paragraph_only() && kind == StyleKind::Character;
            let txt = ensure_menu_ellipsis(cat.translate(item.menu_label_key()));
            (item, txt, disabled)
        })
        .collect();
    Button::new(SharedString::from(format!("{pfx}-btn")))
        .outline()
        .child(
            h_flex()
                .flex_row_dir(cx)
                .items_center()
                .gap_1()
                .child(label)
                .child(lucide_15_icon(IconName::ChevronDown)),
        )
        .dropdown_menu(move |mut menu: PopupMenu, _, _| {
            for (item, txt, disabled) in &menu_items {
                let sub = *item;
                let w = weak.clone();
                menu = menu.item(
                    PopupMenuItem::new(txt.clone())
                        .disabled(*disabled)
                        .on_click(move |_, window, app| {
                            let _ = w.update(app, |view, cx| {
                                open_style_sub_editor(view, target, sub, window, cx);
                            });
                        }),
                );
            }
            menu
        })
        .into_any_element()
}

/// Builds the full dialog footer `[Format ▾] ... [Cancel] [OK]`.
pub(in super::super) fn build_style_editor_footer_with_format(
    target: StyleEditorHostKind,
    kind: StyleKind,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
    on_ok: impl Fn(&mut Window, &mut App) + 'static,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
) -> AnyElement {
    h_flex()
        .flex_row_dir(cx)
        .w_full()
        .items_center()
        .justify_between()
        .gap_2()
        .child(build_format_menu_button(target, kind, weak, cat, cx))
        .child(
            h_flex()
                .flex_row_dir(cx)
                .gap_2()
                .child(
                    Button::new("style-editor-cancel")
                        .outline()
                        .label(cat.translate("common.cancel"))
                        .on_click(move |_, w, a| on_cancel(w, a)),
                )
                .child(
                    Button::new("style-editor-ok")
                        .primary()
                        .label(cat.translate("dialogs.paragraph.ok"))
                        .on_click(move |_, w, a| on_ok(w, a)),
                ),
        )
        .into_any_element()
}

/// Renders the active inline sub-editor (`(body, footer)`), replacing parent Style Editor content while open.
pub(in super::super) fn build_active_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    sub: StyleSubEditor,
    weak: WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> (Vec<AnyElement>, AnyElement) {
    let snap = match target {
        StyleEditorHostKind::New => {
            let s = &ws.dialog_host.new_style;
            QuickFmtSnap {
                kind: s.kind,
                style_id: s.style_id.as_str(),
                bold: s.bold,
                italic: s.italic,
                alignment: s.alignment.as_str(),
                format: &s.format,
                err: s.validation_error.as_deref(),
            }
        }
        StyleEditorHostKind::Modify => {
            let s = &ws.dialog_host.modify_style;
            QuickFmtSnap {
                kind: s.kind,
                style_id: s.style_id.as_str(),
                bold: s.bold,
                italic: s.italic,
                alignment: s.alignment.as_str(),
                format: &s.format,
                err: s.validation_error.as_deref(),
            }
        }
    };

    let mut body = Vec::new();
    body.push(section_heading(cat.translate(sub.menu_label_key()), cx));
    body.extend(error_banner(snap.err, cx));

    let items = match sub {
        StyleSubEditor::Font => build_font_sub_editor(ws, target, &snap, &weak, cat, cx),
        StyleSubEditor::Paragraph => build_para_sub_editor(
            ws,
            target,
            snap.alignment,
            &snap.format.para,
            &weak,
            cat,
            cx,
        ),
        StyleSubEditor::Tabs => build_tabs_sub_editor(ws, target, snap.format, &weak, cat, cx),
        StyleSubEditor::Border => {
            build_border_sub_editor(ws, target, snap.kind, &snap.format.borders, &weak, cat, cx)
        }
        StyleSubEditor::Language => {
            build_language_sub_editor(ws, target, &snap.format.language, &weak, cat, cx)
        }
        StyleSubEditor::Frame => {
            build_frame_sub_editor(ws, target, &snap.format.frame, &weak, cat, cx)
        }
        StyleSubEditor::Numbering => {
            build_numbering_sub_editor(target, &snap.format.numbering, &weak, cat, cx)
        }
        StyleSubEditor::ShortcutKey => build_shortcut_sub_editor(
            ws,
            target,
            snap.style_id,
            &snap.format.shortcut,
            &weak,
            cat,
            cx,
        ),
    };

    let scroll = v_flex()
        .id("style-sub-editor-scroll")
        .flex_1()
        .min_h(px(0.0))
        .max_h(px(480.0))
        .w_full()
        .overflow_y_scrollbar()
        .pr(px(DIALOG_SCROLLBAR_GUTTER_PX))
        .gap_2()
        .children(items)
        .into_any_element();
    body.push(scroll);

    let w_cancel = weak.clone();
    let w_ok = weak;
    let footer = h_flex()
        .flex_row_dir(cx)
        .w_full()
        .justify_flex_end()
        .gap_2()
        .child(
            Button::new("style-sub-cancel")
                .outline()
                .label(cat.translate("common.cancel"))
                .on_click(move |_, window, app| {
                    let _ = w_cancel.update(app, |view, cx| {
                        let _ = cancel_style_sub_editor(view, target, window, cx);
                    });
                }),
        )
        .child(
            Button::new("style-sub-ok")
                .primary()
                .label(cat.translate("dialogs.paragraph.ok"))
                .on_click(move |_, window, app| {
                    let _ = w_ok.update(app, |view, cx| {
                        let _ = confirm_style_sub_editor(view, target, window, cx);
                    });
                }),
        )
        .into_any_element();
    (body, footer)
}

pub(super) fn build_font_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    snap: &QuickFmtSnap<'_>,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let bold = snap.bold;
    let italic = snap.italic;
    let font = &snap.format.font;
    let host = &ws.dialog_host;
    let mut items = Vec::new();

    items.push(form_grid_pair(
        form_row(
            cat.translate("revisions.formattingDetails.fontFamily"),
            input_control_full_width(host, "style_fmt.font_family"),
            cx,
        ),
        form_row(
            cat.translate("revisions.formattingDetails.fontSize"),
            render_numeric_stepper(
                host,
                weak.clone(),
                NumericStepperConfig {
                    key: "style_fmt.font_size",
                    kind: StepperValueKind::FontSizePt,
                    system: MeasurementSystem::Metric,
                    width_px: 150.0,
                    cat,
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("formattingBar.fontColor"),
            input_control_full_width(host, "style_fmt.font_color"),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFont.underlineColor"),
            input_control_full_width(host, "style_fmt.ul_color"),
            cx,
        ),
        cx,
    ));

    let ul_opts = [
        (
            "none".to_owned(),
            cat.translate("revisions.formattingDetails.none"),
        ),
        (
            "single".to_owned(),
            cat.translate("revisions.formattingDetails.single"),
        ),
        (
            "double".to_owned(),
            cat.translate("revisions.formattingDetails.double"),
        ),
        (
            "dotted".to_owned(),
            cat.translate("stylesDialog.fmtBorder.dotted"),
        ),
        (
            "dash".to_owned(),
            cat.translate("stylesDialog.fmtBorder.dashed"),
        ),
        (
            "wave".to_owned(),
            cat.translate("dialogs.insertShape.presetWave"),
        ),
    ];
    let w_ul = weak.clone();
    let hl_opts = build_highlight_options(cat);
    let w_hl = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("formattingBar.underline"),
            render_str_dropdown(
                "style-fmt-ul",
                &ul_opts,
                &font.underline,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_ul.update(app, |view, cx| {
                        mutate_host_target(view, target, |t| {
                            t.format.font.underline = next_s;
                        });
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("stylesDialog.fmtFont.highlight"),
            render_str_dropdown(
                "style-fmt-hl",
                &hl_opts,
                &font.highlight,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_hl.update(app, |view, cx| {
                        mutate_host_target(view, target, |t| {
                            t.format.font.highlight = next_s;
                        });
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    let w_b = weak.clone();
    let w_i = weak.clone();
    let w_s = weak.clone();
    let w_ds = weak.clone();
    let w_cap = weak.clone();
    let w_sc = weak.clone();
    let w_sup = weak.clone();
    let w_sub = weak.clone();
    let w_hid = weak.clone();

    items.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_3()
            .child(render_checkbox_line(
                "sfmt-bold",
                cat.translate("formattingBar.bold"),
                bold,
                move |c, _, app| {
                    let _ = w_b.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| *t.bold = *c);
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-ital",
                cat.translate("formattingBar.italic"),
                italic,
                move |c, _, app| {
                    let _ = w_i.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| *t.italic = *c);
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-strike",
                cat.translate("formattingBar.strikethrough"),
                font.strike,
                move |c, _, app| {
                    let _ = w_s.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.font.strike = *c);
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-dstrike",
                cat.translate("dialogs.font.doubleStrike"),
                font.double_strike,
                move |c, _, app| {
                    let _ = w_ds.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.font.double_strike = *c);
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-caps",
                cat.translate("dialogs.font.allCaps"),
                font.caps,
                move |c, _, app| {
                    let _ = w_cap.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.font.caps = *c;
                            if *c {
                                t.format.font.small_caps = false;
                            }
                        });
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-scaps",
                cat.translate("dialogs.font.smallCaps"),
                font.small_caps,
                move |c, _, app| {
                    let _ = w_sc.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.font.small_caps = *c;
                            if *c {
                                t.format.font.caps = false;
                            }
                        });
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-sup",
                cat.translate("formattingBar.superscript"),
                font.superscript,
                move |c, _, app| {
                    let _ = w_sup.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.font.superscript = *c;
                            if *c {
                                t.format.font.subscript = false;
                            }
                        });
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-sub",
                cat.translate("formattingBar.subscript"),
                font.subscript,
                move |c, _, app| {
                    let _ = w_sub.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| {
                            t.format.font.subscript = *c;
                            if *c {
                                t.format.font.superscript = false;
                            }
                        });
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-hid",
                cat.translate("stylesDialog.fmtFont.hidden"),
                font.hidden,
                move |c, _, app| {
                    let _ = w_hid.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.font.hidden = *c);
                        cx.notify();
                    });
                },
            ))
            .into_any_element(),
    );

    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.font.letterSpacing"),
            input_control_full_width(host, "style_fmt.spacing"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.font.charScale"),
            input_control_full_width(host, "style_fmt.scale"),
            cx,
        ),
        cx,
    ));
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.font.position"),
            input_control_full_width(host, "style_fmt.position"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.font.kerningThreshold"),
            input_control_full_width(host, "style_fmt.kern"),
            cx,
        ),
        cx,
    ));

    let _ = text_color_swatches();
    items
}

pub(super) fn build_highlight_options(cat: &Catalog) -> Vec<(String, String)> {
    let mut opts = vec![(
        "none".to_owned(),
        cat.translate("dialogs.paragraph.specialNone"),
    )];
    for sw in highlight_color_swatches() {
        opts.push((sw.payload.to_owned(), cat.translate(sw.label_key)));
    }
    opts
}

pub(super) fn build_para_sub_editor(
    ws: &AppWorkspaceView,
    target: StyleEditorHostKind,
    align: &str,
    para: &StyleParagraphExtDraft,
    weak: &WeakEntity<AppWorkspaceView>,
    cat: &Catalog,
    cx: &App,
) -> Vec<AnyElement> {
    let host = &ws.dialog_host;
    let mut items = Vec::new();
    let align_opts = [
        (
            "left".to_owned(),
            cat.translate("dialogs.paragraph.alignLeft"),
        ),
        (
            "center".to_owned(),
            cat.translate("dialogs.paragraph.alignCenter"),
        ),
        (
            "right".to_owned(),
            cat.translate("dialogs.paragraph.alignRight"),
        ),
        (
            "both".to_owned(),
            cat.translate("dialogs.paragraph.alignJustify"),
        ),
    ];
    let outline_opts = build_outline_options(cat);
    let w_al = weak.clone();
    let w_ol = weak.clone();
    let ol_cur = para
        .outline_level
        .map_or_else(|| "body".to_owned(), |l| l.to_string());
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.paragraph.alignment"),
            render_str_dropdown(
                "sfmt-para-align",
                &align_opts,
                align,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_al.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| *t.alignment = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("styleInspector.outlineLevel"),
            render_str_dropdown(
                "sfmt-para-outline",
                &outline_opts,
                &ol_cur,
                160.0,
                move |next, _, app| {
                    let next_s = next.parse::<u8>().ok().filter(|n| (1..=9).contains(n));
                    let _ = w_ol.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.outline_level = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("revisions.formattingDetails.leftIndent"),
            input_control_full_width(host, "style_fmt.p_left"),
            cx,
        ),
        form_row(
            cat.translate("revisions.formattingDetails.rightIndent"),
            input_control_full_width(host, "style_fmt.p_right"),
            cx,
        ),
        cx,
    ));

    let sp_opts = [
        (
            "none".to_owned(),
            cat.translate("dialogs.paragraph.specialNone"),
        ),
        (
            "firstLine".to_owned(),
            cat.translate("dialogs.paragraph.specialFirstLine"),
        ),
        (
            "hanging".to_owned(),
            cat.translate("dialogs.paragraph.specialHanging"),
        ),
    ];
    let w_sp = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.paragraph.special"),
            render_str_dropdown(
                "sfmt-para-special",
                &sp_opts,
                &para.special_indent,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_sp.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.special_indent = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.paragraph.by"),
            input_control_full_width(host, "style_fmt.p_special"),
            cx,
        ),
        cx,
    ));

    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.paragraph.spaceBefore"),
            input_control_full_width(host, "style_fmt.p_before"),
            cx,
        ),
        form_row(
            cat.translate("dialogs.paragraph.spaceAfter"),
            input_control_full_width(host, "style_fmt.p_after"),
            cx,
        ),
        cx,
    ));

    let lr_opts = [
        (
            "multiple".to_owned(),
            cat.translate("dialogs.paragraph.ruleMultiple"),
        ),
        (
            "atLeast".to_owned(),
            cat.translate("dialogs.paragraph.ruleAtLeast"),
        ),
        (
            "exact".to_owned(),
            cat.translate("dialogs.paragraph.ruleExactly"),
        ),
    ];
    let w_lr = weak.clone();
    items.push(form_grid_pair(
        form_row(
            cat.translate("dialogs.paragraph.lineSpacing"),
            render_str_dropdown(
                "sfmt-para-linerule",
                &lr_opts,
                &para.line_rule,
                160.0,
                move |next, _, app| {
                    let next_s = next.to_owned();
                    let _ = w_lr.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.line_rule = next_s);
                        cx.notify();
                    });
                },
                cx,
            ),
            cx,
        ),
        form_row(
            cat.translate("dialogs.paragraph.at"),
            input_control_full_width(host, "style_fmt.p_line"),
            cx,
        ),
        cx,
    ));

    let w_c = weak.clone();
    let w_w = weak.clone();
    let w_kn = weak.clone();
    let w_kl = weak.clone();
    let w_pb = weak.clone();
    let w_hy = weak.clone();
    let w_ln = weak.clone();
    let w_rtl = weak.clone();
    items.push(
        h_flex()
            .flex_row_dir(cx)
            .flex_wrap()
            .gap_3()
            .child(render_checkbox_line(
                "sfmt-ctx",
                cat.translate("dialogs.paragraph.contextualSpacing"),
                para.contextual_spacing,
                move |c, _, app| {
                    let _ = w_c.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.contextual_spacing = *c);
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-widow",
                cat.translate("dialogs.paragraph.widowControl"),
                para.widow_control,
                move |c, _, app| {
                    let _ = w_w.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.widow_control = *c);
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-knext",
                cat.translate("dialogs.paragraph.keepNext"),
                para.keep_next,
                move |c, _, app| {
                    let _ = w_kn.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.keep_next = *c);
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-klines",
                cat.translate("dialogs.paragraph.keepLines"),
                para.keep_lines,
                move |c, _, app| {
                    let _ = w_kl.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.keep_lines = *c);
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-pbb",
                cat.translate("dialogs.paragraph.pageBreakBefore"),
                para.page_break_before,
                move |c, _, app| {
                    let _ = w_pb.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.page_break_before = *c);
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-hyp",
                cat.translate("dialogs.hyphenation.suppressParagraph"),
                para.suppress_auto_hyphens,
                move |c, _, app| {
                    let _ = w_hy.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.suppress_auto_hyphens = *c);
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-lnum",
                cat.translate("dialogs.paragraph.suppressLineNumbers"),
                para.suppress_line_numbers,
                move |c, _, app| {
                    let _ = w_ln.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.suppress_line_numbers = *c);
                        cx.notify();
                    });
                },
            ))
            .child(render_checkbox_line(
                "sfmt-bidi",
                cat.translate("dialogs.paragraph.directionRtl"),
                para.bidi,
                move |c, _, app| {
                    let _ = w_rtl.update(app, |v, cx| {
                        mutate_host_target(v, target, |t| t.format.para.bidi = *c);
                        cx.notify();
                    });
                },
            ))
            .into_any_element(),
    );

    items
}

pub(super) fn build_outline_options(cat: &Catalog) -> Vec<(String, String)> {
    let mut out = vec![(
        "body".to_owned(),
        cat.translate("dialogs.paragraph.outlineBodyText"),
    )];
    for lvl in 1..=9 {
        out.push((lvl.to_string(), format!("Level {lvl}")));
    }
    out
}
