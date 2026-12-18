use super::*;

pub(super) fn prepare_formatting_and_insert_dialog(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    let sys = ws.state.measurement_system;
    let unit = sys.default_length_unit();
    match dialog {
        ActiveDialog::Font => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::Font);
            let st = if preserve {
                ws.dialog_host.font.clone()
            } else {
                let mut fresh =
                    formatting_dialogs::FontDialogState::from_session(&ws.state.session);
                fresh.refresh_capabilities(&mut ws.state.session);
                fresh
            };
            sync_font_inputs(ws, st, window, cx);
            Some("font.family")
        }
        ActiveDialog::Paragraph | ActiveDialog::Tabs => {
            let preserve = ws.dialog_host.pending_preserve_dialog.take() == Some(dialog);
            let mut st = if preserve {
                ws.dialog_host.paragraph.clone()
            } else {
                formatting_dialogs::ParagraphDialogState::from_session_with_system(
                    &ws.state.session,
                    sys,
                )
            };
            if let Some(tab) = ws.dialog_host.pending_paragraph_tab.take() {
                st.active_tab = tab;
            } else if dialog == ActiveDialog::Tabs && !preserve {
                st.active_tab = formatting_dialogs::ParagraphDialogTab::Tabs;
            }
            if let Some(tab_pt) = ws.dialog_host.pending_tab_stop_pt.take() {
                st.tabs.position_pt_text = format_length(tab_pt, st.tabs.unit());
            }
            let zero_u = format_length(0.0, unit);
            let def_special = format_length(36.0, unit);
            let line_ph = if st.line_rule == "auto" {
                "1.15"
            } else {
                "14 pt"
            };
            sync_input_pair(
                ws,
                "para.left",
                &st.left_indent_pt_text,
                &zero_u,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.right",
                &st.right_indent_pt_text,
                &zero_u,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.special",
                &st.special_by_pt_text,
                &def_special,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.before",
                &st.space_before_pt_text,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.after",
                &st.space_after_pt_text,
                "8 pt",
                window,
                cx,
            );
            sync_input_pair(ws, "para.line", &st.line_value_text, line_ph, window, cx);
            sync_input_pair(
                ws,
                "para.font_family",
                &st.font.family,
                "Calibri",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.font_size",
                &st.font.size_pt_text,
                "11 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.font_ls",
                &st.font.letter_spacing_text,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.font_pos",
                &st.font.position_text,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.font_color",
                &st.font.color_hex,
                "auto",
                window,
                cx,
            );
            let bdr_w = format_length(f64::from(st.borders.width_eighths_pt) / 8.0, LengthUnit::Pt);
            sync_input_pair(ws, "para.bdr_width", &bdr_w, "0.75 pt", window, cx);
            sync_input_pair(
                ws,
                "para.bdr_color",
                &st.borders.color_hex,
                "000000",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.bdr_shading",
                &st.borders.shading_fill_hex,
                "clear",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.tab_pos",
                &st.tabs.position_pt_text,
                &def_special,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.tab_default",
                &st.default_tab_stop_text,
                &def_special,
                window,
                cx,
            );
            sync_input_pair(ws, "para.pad_top", &st.pad_top_pt_text, "0 pt", window, cx);
            sync_input_pair(
                ws,
                "para.pad_bottom",
                &st.pad_bottom_pt_text,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.pad_left",
                &st.pad_left_pt_text,
                "0 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "para.pad_right",
                &st.pad_right_pt_text,
                "0 pt",
                window,
                cx,
            );
            ws.dialog_host.paragraph = st;
            if ws.dialog_host.paragraph.active_tab == formatting_dialogs::ParagraphDialogTab::Tabs {
                Some("para.tab_pos")
            } else {
                Some("para.left")
            }
        }
        ActiveDialog::BordersAndShading => {
            let preserve = ws.dialog_host.pending_preserve_dialog.take()
                == Some(ActiveDialog::BordersAndShading);
            let st = if preserve {
                ws.dialog_host.borders.clone()
            } else {
                formatting_dialogs::BordersShadingDialogState::from_session(&ws.state.session)
            };
            let width_str = format_length(f64::from(st.width_eighths_pt) / 8.0, LengthUnit::Pt);
            sync_input_pair(ws, "borders.width", &width_str, "0.75 pt", window, cx);
            sync_input_pair(ws, "borders.color", &st.color_hex, "000000", window, cx);
            sync_input_pair(
                ws,
                "borders.shading",
                &st.shading_fill_hex,
                "clear",
                window,
                cx,
            );
            ws.dialog_host.borders = st;
            Some("borders.color")
        }
        ActiveDialog::PageBorders => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::PageBorders);
            let st = if preserve {
                ws.dialog_host.page_borders.clone()
            } else {
                formatting_dialogs::PageBordersDialogState::from_session(&ws.state.session)
            };
            let width_str = format_length(f64::from(st.width_eighths_pt) / 8.0, LengthUnit::Pt);
            sync_input_pair(ws, "page_borders.width", &width_str, "0.75 pt", window, cx);
            sync_input_pair(
                ws,
                "page_borders.color",
                &st.color_hex,
                "000000",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "page_borders.space",
                &st.space_pt_text,
                "24 pt",
                window,
                cx,
            );
            ws.dialog_host.page_borders = st;
            Some("page_borders.color")
        }
        ActiveDialog::PageSetup => {
            let st = formatting_dialogs::PageSetupDialogState::from_session_with_system(
                &ws.state.session,
                sys,
            );
            let w_ph = format_length(612.0, unit);
            let h_ph = format_length(792.0, unit);
            let m_ph = format_length(72.0, unit);
            let g_ph = format_length(0.0, unit);
            let cs_ph = format_length(36.0, unit);
            sync_input_pair(ws, "page.width", &st.width_in_text, &w_ph, window, cx);
            sync_input_pair(ws, "page.height", &st.height_in_text, &h_ph, window, cx);
            sync_input_pair(ws, "page.m_top", &st.margin_top_in_text, &m_ph, window, cx);
            sync_input_pair(
                ws,
                "page.m_bottom",
                &st.margin_bottom_in_text,
                &m_ph,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "page.m_left",
                &st.margin_left_in_text,
                &m_ph,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "page.m_right",
                &st.margin_right_in_text,
                &m_ph,
                window,
                cx,
            );
            sync_input_pair(ws, "page.gutter", &st.gutter_text, &g_ph, window, cx);
            sync_input_pair(
                ws,
                "page.cols_count",
                &st.columns_count_text,
                "1",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "page.cols_space",
                &st.columns_space_text,
                &cs_ph,
                window,
                cx,
            );
            ws.dialog_host.page_setup = st;
            Some("page.m_top")
        }
        ActiveDialog::TableProperties => {
            let preserve = ws.dialog_host.pending_preserve_dialog.take()
                == Some(ActiveDialog::TableProperties);
            let st = if preserve {
                ws.dialog_host.table_props.clone()
            } else {
                formatting_dialogs::TablePropertiesDialogState::from_session_with_system(
                    &ws.state.session,
                    sys,
                )
            };
            let tw_ph = format_length(468.0, unit);
            sync_input_pair(
                ws,
                "table.width",
                &st.table_width_pt_text,
                &tw_ph,
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "table.cell_fill",
                &st.cell_fill_hex,
                "clear",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "table.col_widths",
                &st.column_widths_pt_text,
                "",
                window,
                cx,
            );
            for (key, txt, ph) in [
                ("table.indent", &st.table_indent_pt_text, "0 cm"),
                ("table.cell_spacing", &st.cell_spacing_text, "0 cm"),
                ("table.def_mar_top", &st.def_mar_top_text, "0 cm"),
                ("table.def_mar_left", &st.def_mar_left_text, "0.19 cm"),
                ("table.def_mar_bottom", &st.def_mar_bottom_text, "0 cm"),
                ("table.def_mar_right", &st.def_mar_right_text, "0.19 cm"),
                ("table.row_height", &st.row_height_text, "0.5 cm"),
                ("table.col_width", &st.col_width_text, "3 cm"),
                ("table.cell_width", &st.cell_width_text, "3 cm"),
                ("table.cell_mar_top", &st.cell_mar_top_text, "0 cm"),
                ("table.cell_mar_left", &st.cell_mar_left_text, "0.19 cm"),
                ("table.cell_mar_bottom", &st.cell_mar_bottom_text, "0 cm"),
                ("table.cell_mar_right", &st.cell_mar_right_text, "0.19 cm"),
                ("table.pos_x", &st.pos_x_text, "0 cm"),
                ("table.pos_y", &st.pos_y_text, "0 cm"),
                ("table.pos_top", &st.pos_dist_top_text, "0 cm"),
                ("table.pos_left", &st.pos_dist_left_text, "0.32 cm"),
                ("table.pos_bottom", &st.pos_dist_bottom_text, "0 cm"),
                ("table.pos_right", &st.pos_dist_right_text, "0.32 cm"),
                ("table.alt_title", &st.alt_title, ""),
                ("table.alt_description", &st.alt_description, ""),
            ] {
                sync_input_pair(ws, key, txt, ph, window, cx);
            }
            sync_input_pair(
                ws,
                "table.insert_cols",
                &ws.dialog_host.insert_table.cols_text.clone(),
                "3",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "table.insert_rows",
                &ws.dialog_host.insert_table.rows_text.clone(),
                "3",
                window,
                cx,
            );
            let has_table = st.has_table;
            ws.dialog_host.table_props = st;
            if has_table {
                Some("table.width")
            } else {
                Some("table.insert_cols")
            }
        }
        ActiveDialog::InsertTable => {
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::InsertTable);
            if !preserve {
                ws.dialog_host.insert_table =
                    formatting_dialogs::InsertTableDialogState::from_system(sys);
                ws.dialog_host.insert_table_error = None;
            }
            let cols = ws.dialog_host.insert_table.cols_text.clone();
            let rows = ws.dialog_host.insert_table.rows_text.clone();
            let width_s = ws.dialog_host.insert_table.width_pt_text.clone();
            let width_ph = format_length(468.0, unit);
            sync_input_pair(ws, "table.insert_cols", &cols, "3", window, cx);
            sync_input_pair(ws, "table.insert_rows", &rows, "3", window, cx);
            sync_input_pair(ws, "table.insert_width", &width_s, &width_ph, window, cx);
            Some("table.insert_cols")
        }
        ActiveDialog::SplitCell => {
            let st = formatting_dialogs::SplitCellDialogState::default();
            sync_input_pair(ws, "table.split_cols", &st.cols_text, "2", window, cx);
            sync_input_pair(ws, "table.split_rows", &st.rows_text, "1", window, cx);
            ws.dialog_host.split_cell = st;
            Some("table.split_cols")
        }
        ActiveDialog::TableFormula => {
            let st = formatting_dialogs::TableFormulaDialogState::from_session(&ws.state.session);
            let fmt_ph = formatting_dialogs::locale_table_formula_formats(&st.lang_tag)
                .into_iter()
                .nth(1)
                .map_or_else(|| "#,##0.00".to_owned(), |(v, _)| v);
            sync_input_pair(
                ws,
                "table.formula_expr",
                &st.formula_text,
                "=SUM(ABOVE)",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "table.formula_format",
                &st.number_format,
                &fmt_ph,
                window,
                cx,
            );
            ws.dialog_host.table_formula = st;
            Some("table.formula_expr")
        }
        ActiveDialog::TableSort => {
            ws.dialog_host.table_sort =
                formatting_dialogs::TableSortDialogState::from_session(&ws.state.session);
            None
        }
        ActiveDialog::ConvertTextTable { table_to_text } => {
            let st = formatting_dialogs::ConvertTextTableDialogState::from_session(
                &ws.state.session,
                table_to_text,
            );
            sync_input_pair(
                ws,
                "table.convert_custom_sep",
                &st.custom_char_text,
                ";",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "table.convert_cols",
                &st.column_count_text,
                "1",
                window,
                cx,
            );
            ws.dialog_host.convert_text_table = st;
            if table_to_text {
                None
            } else {
                Some("table.convert_cols")
            }
        }
        ActiveDialog::ImageProperties
        | ActiveDialog::ImageCrop
        | ActiveDialog::ImageResize
        | ActiveDialog::ShapeResize => prepare_image_inputs(ws, dialog, sys, window, cx),
        ActiveDialog::CompressImage => {
            let st = formatting_dialogs::CompressImageDialogState::from_session(&ws.state.session);
            sync_input_pair(
                ws,
                "compress.custom_ppi",
                &st.custom_ppi_text,
                "150",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "compress.quality",
                &st.jpeg_quality_text,
                "85",
                window,
                cx,
            );
            ws.dialog_host.compress_image = st;
            Some("compress.quality")
        }
        ActiveDialog::InsertShape => {
            ws.dialog_host.insert_shape = formatting_dialogs::InsertShapeDialogState {
                active_section: formatting_dialogs::InsertShapeSection::default_for_recent(
                    !ws.state.settings.recent_shapes.is_empty(),
                ),
                ..Default::default()
            };
            None
        }
        ActiveDialog::ShapeProperties => {
            let st =
                formatting_dialogs::ShapePropertiesDialogState::from_session(&ws.state.session);
            sync_input_pair(
                ws,
                "shape.fill_hex",
                &st.fill_hex_text,
                "4F81BD",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "shape.stroke_hex",
                &st.stroke_hex_text,
                "2F5597",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "shape.stroke_width",
                &st.stroke_width_pt_text,
                "1 pt",
                window,
                cx,
            );
            sync_input_pair(ws, "shape.body_text", &st.body_text, "", window, cx);
            sync_input_pair(
                ws,
                "shape.margin_l",
                &st.margin_left_pt_text,
                "7.2 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "shape.margin_t",
                &st.margin_top_pt_text,
                "3.6 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "shape.margin_r",
                &st.margin_right_pt_text,
                "7.2 pt",
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "shape.margin_b",
                &st.margin_bottom_pt_text,
                "3.6 pt",
                window,
                cx,
            );
            ws.dialog_host.shape_properties = st;
            Some("shape.body_text")
        }
        ActiveDialog::SmartArt => {
            ws.dialog_host.release_smartart_preview();
            let st = formatting_dialogs::SmartArtDialogState::from_session(&ws.state.session);
            sync_input_pair(
                ws,
                "smartart.node_label",
                &st.selected_label_text,
                "",
                window,
                cx,
            );
            ws.dialog_host.smart_art = st;
            ws.refresh_smartart_dialog_preview();
            Some("smartart.node_label")
        }
        ActiveDialog::InsertBarcode => {
            ws.dialog_host.release_barcode_preview();
            let preserve =
                ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::InsertBarcode);
            if !preserve {
                ws.dialog_host.barcode =
                    formatting_dialogs::BarcodeDialogState::from_session_with_system(
                        &ws.state.session,
                        sys,
                    );
            }
            ws.dialog_host.syncing_barcode_fields = true;
            let payload = ws.dialog_host.barcode.payload.clone();
            let fg = ws.dialog_host.barcode.fg_hex_text.clone();
            let bg = ws.dialog_host.barcode.bg_hex_text.clone();
            let w_str = ws.dialog_host.barcode.width_pt_text.clone();
            let h_str = ws.dialog_host.barcode.height_pt_text.clone();
            let w_ph = format_length(144.0, unit);
            sync_input_pair(ws, "barcode.payload", &payload, "", window, cx);
            sync_input_pair(ws, "barcode.fg_hex", &fg, "000000", window, cx);
            sync_input_pair(ws, "barcode.bg_hex", &bg, "FFFFFF", window, cx);
            sync_input_pair(ws, "barcode.width", &w_str, &w_ph, window, cx);
            sync_input_pair(ws, "barcode.height", &h_str, &w_ph, window, cx);
            ws.dialog_host.syncing_barcode_fields = false;
            ws.refresh_barcode_dialog_preview();
            Some("barcode.payload")
        }
        ActiveDialog::InsertMediaOle => {
            let default_tab = ws
                .dialog_host
                .pending_media_ole_tab
                .take()
                .unwrap_or_default();
            let st = formatting_dialogs::MediaOleDialogState::from_session(
                &ws.state.session,
                default_tab,
            );
            let ole_p = st.ole_path.clone();
            let med_p = st.media_path.clone();
            let post_p = st.poster_path.clone();
            let url_v = st.online_url.clone();
            let lbl_v = st.display_label.clone();
            let active_tab = st.active_tab;
            ws.dialog_host.media_ole = st;
            sync_input_pair(ws, "media_ole.ole_path", &ole_p, "", window, cx);
            sync_input_pair(ws, "media_ole.media_path", &med_p, "", window, cx);
            sync_input_pair(ws, "media_ole.poster_path", &post_p, "", window, cx);
            sync_input_pair(ws, "media_ole.online_url", &url_v, "https://", window, cx);
            sync_input_pair(ws, "media_ole.label", &lbl_v, "", window, cx);
            Some(match active_tab {
                formatting_dialogs::MediaOleTab::Ole => "media_ole.ole_path",
                formatting_dialogs::MediaOleTab::Media => "media_ole.media_path",
                formatting_dialogs::MediaOleTab::Online => "media_ole.online_url",
            })
        }
        ActiveDialog::ContentControl => prepare_content_control_dialog(ws, window, cx),
        ActiveDialog::Hyperlink => {
            let st = formatting_dialogs::HyperlinkDialogState::from_session(&ws.state.session);
            let cat = catalog(ws.state.session.locale());
            sync_input_pair(
                ws,
                "hyperlink.text",
                &st.text,
                &cat.translate("hyperlinkPopup.displayTextPlaceholder"),
                window,
                cx,
            );
            sync_input_pair(
                ws,
                "hyperlink.url",
                &st.url,
                &cat.translate("hyperlinkPopup.urlPlaceholder"),
                window,
                cx,
            );
            sync_input_pair(ws, "hyperlink.anchor", &st.anchor, "", window, cx);
            sync_input_pair(ws, "hyperlink.tip", &st.tooltip, "", window, cx);
            ws.dialog_host.hyperlink = st;
            Some("hyperlink.url")
        }
        ActiveDialog::Bookmark => {
            let st = formatting_dialogs::BookmarkDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "bookmark.name", &st.name, "", window, cx);
            ws.dialog_host.bookmark = st;
            Some("bookmark.name")
        }
        ActiveDialog::Equation => {
            ws.dialog_host.release_equation_preview();
            let target_id = ws.dialog_host.pending_equation_id.take();
            let template_slot = ws.dialog_host.pending_equation_slot.take();
            let st = formatting_dialogs::EquationDialogState::from_session(
                &mut ws.state.session,
                target_id,
                template_slot,
            );
            let ph =
                catalog(ws.state.session.locale()).translate("dialogs.equation.latexPlaceholder");
            ws.dialog_host.equation = st;
            ws.dialog_host.syncing_equation_text = true;
            let val = ws.dialog_host.equation.source_text.clone();
            sync_input_pair(ws, "equation.text", &val, &ph, window, cx);
            ws.dialog_host.syncing_equation_text = false;
            ws.refresh_equation_dialog_preview();
            Some("equation.text")
        }
        ActiveDialog::Watermark => {
            let st = formatting_dialogs::WatermarkDialogState::default();
            sync_input_pair(ws, "watermark.text", &st.text, "CONFIDENTIAL", window, cx);
            sync_input_pair(ws, "watermark.font", &st.font_family, "Calibri", window, cx);
            sync_input_pair(ws, "watermark.color", &st.color_hex, "808080", window, cx);
            sync_input_pair(ws, "watermark.pic_path", &st.picture_path, "", window, cx);
            sync_input_pair(
                ws,
                "watermark.pic_scale",
                &st.picture_scale_pct,
                "auto",
                window,
                cx,
            );
            ws.dialog_host.watermark = st;
            Some("watermark.text")
        }
        ActiveDialog::DropCap => {
            let st = formatting_dialogs::DropCapDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "dropcap.font", &st.font_family, "Calibri", window, cx);
            sync_input_pair(ws, "dropcap.lines", &st.lines_text, "3", window, cx);
            sync_input_pair(ws, "dropcap.chars", &st.char_count_text, "1", window, cx);
            sync_input_pair(
                ws,
                "dropcap.distance",
                &st.distance_pt_text,
                "0 pt",
                window,
                cx,
            );
            ws.dialog_host.drop_cap = st;
            Some("dropcap.font")
        }
        ActiveDialog::LineNumbers => {
            let st = formatting_dialogs::LineNumbersDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "ln.start", &st.start_at_text, "1", window, cx);
            sync_input_pair(ws, "ln.count_by", &st.count_by_text, "1", window, cx);
            sync_input_pair(
                ws,
                "ln.distance",
                &st.from_text_pt_text,
                "18 pt",
                window,
                cx,
            );
            ws.dialog_host.line_numbers = st;
            Some("ln.start")
        }
        ActiveDialog::MultilevelList => {
            let st = formatting_dialogs::MultilevelListDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "ml.lvl_text", &st.lvl_text_input, "%1", window, cx);
            sync_input_pair(ws, "ml.start", &st.start_at_text, "1", window, cx);
            sync_input_pair(ws, "ml.left", &st.left_indent_pt_text, "18 pt", window, cx);
            sync_input_pair(
                ws,
                "ml.hanging",
                &st.hanging_indent_pt_text,
                "18 pt",
                window,
                cx,
            );
            sync_input_pair(ws, "ml.style_name", &st.list_style_name, "", window, cx);
            ws.dialog_host.multilevel_list = st;
            Some("ml.lvl_text")
        }
        ActiveDialog::Caption => {
            let st = formatting_dialogs::CaptionDialogState::from_session(&mut ws.state.session);
            sync_input_pair(ws, "cap.custom_label", &st.custom_label, "", window, cx);
            sync_input_pair(ws, "cap.text", &st.caption_text, "", window, cx);
            ws.dialog_host.caption = st;
            Some("cap.text")
        }
        ActiveDialog::TableOfFigures => {
            ws.dialog_host.table_of_figures =
                formatting_dialogs::TableOfFiguresDialogState::from_session(&mut ws.state.session);
            None
        }
        ActiveDialog::CrossReference => {
            ws.dialog_host.cross_reference =
                formatting_dialogs::CrossReferenceDialogState::from_session(&mut ws.state.session);
            None
        }
        ActiveDialog::MarkIndexEntry => {
            let st = formatting_dialogs::MarkIndexEntryDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "mark_index.main", &st.main_entry, "", window, cx);
            sync_input_pair(ws, "mark_index.sub", &st.sub_entry, "", window, cx);
            sync_input_pair(
                ws,
                "mark_index.cross_ref",
                &st.cross_ref_text,
                "See ",
                window,
                cx,
            );
            ws.dialog_host.mark_index_entry = st;
            Some("mark_index.main")
        }
        ActiveDialog::MarkTocEntry => {
            let st = formatting_dialogs::MarkTocEntryDialogState::from_session(&ws.state.session);
            sync_input_pair(ws, "mark_toc.entry", &st.entry_text, "", window, cx);
            sync_input_pair(ws, "mark_toc.identifier", &st.identifier, "C", window, cx);
            ws.dialog_host.mark_toc_entry = st;
            Some("mark_toc.entry")
        }
        ActiveDialog::InsertIndex => {
            let st =
                formatting_dialogs::InsertIndexDialogState::from_session(&mut ws.state.session);
            sync_input_pair(ws, "index.columns", &st.columns_text, "2", window, cx);
            ws.dialog_host.insert_index = st;
            Some("index.columns")
        }
        ActiveDialog::ManageSources => {
            let st = formatting_dialogs::ManageSourcesDialogState::from_session(&ws.state.session);
            sync_manage_sources_inputs_pair(ws, &st, window, cx);
            let focus_key = if st.sources.is_empty() {
                "bib.tag"
            } else {
                "bib.search"
            };
            ws.dialog_host.manage_sources = st;
            Some(focus_key)
        }
        ActiveDialog::InsertCitation => {
            let st =
                formatting_dialogs::InsertCitationDialogState::from_session(&mut ws.state.session);
            sync_input_pair(ws, "cite.search", &st.search_query, "", window, cx);
            sync_input_pair(ws, "cite.pages", &st.pages, "12-15", window, cx);
            ws.dialog_host.insert_citation = st;
            Some("cite.search")
        }
        ActiveDialog::MasterDocument => {
            if ws.dialog_host.pending_preserve_dialog.take() == Some(ActiveDialog::MasterDocument) {
                ws.dialog_host
                    .master_document
                    .refresh_from_session(&ws.state.session, None);
            } else {
                ws.dialog_host.master_document =
                    formatting_dialogs::MasterDocumentDialogState::from_session(&ws.state.session);
            }
            None
        }
        _ => None,
    }
}

pub(super) fn prepare_content_control_dialog(
    ws: &mut AppWorkspaceView,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) -> Option<&'static str> {
    let force_insert = ws.dialog_host.pending_content_control_insert;
    ws.dialog_host.pending_content_control_insert = false;
    let edit_id = if force_insert {
        None
    } else {
        crate::ui::canvas_interaction::active_sdt_for_session(&ws.state.session)
    };
    let st =
        formatting_dialogs::ContentControlDialogState::from_session(&ws.state.session, edit_id);
    let pairs = [
        ("cc.alias", st.alias.clone(), ""),
        ("cc.tag", st.tag.clone(), ""),
        ("cc.placeholder", st.placeholder.clone(), ""),
        ("cc.tab_index", st.tab_index_text.clone(), ""),
        ("cc.item_display", st.item_display_input.clone(), ""),
        ("cc.item_value", st.item_value_input.clone(), ""),
        ("cc.date_format", st.date_format.clone(), "YYYY-MM-DD"),
        ("cc.date_locale", st.date_locale.clone(), "en-US"),
        ("cc.picture_path", st.picture_path.clone(), ""),
        ("cc.picture_alt", st.picture_alt.clone(), ""),
        ("cc.val_min", st.val_min_text.clone(), ""),
        ("cc.val_max", st.val_max_text.clone(), ""),
        ("cc.val_pattern", st.val_pattern.clone(), ""),
        ("cc.val_message", st.val_message.clone(), ""),
        ("cc.sample", st.sample_value.clone(), ""),
    ];
    ws.dialog_host.content_control = st;
    for (key, val, ph) in pairs {
        sync_input_pair(ws, key, &val, ph, window, cx);
    }
    if let Some(input) = ws.dialog_host.inputs.get("cc.sample") {
        let example = ws
            .dialog_host
            .content_control
            .postal_country
            .map_or("", |c| c.details().3);
        input.update(cx, |field, cx| field.set_placeholder(example, window, cx));
    }
    Some("cc.alias")
}

pub(super) fn apply_content_control_input(
    st: &mut formatting_dialogs::ContentControlDialogState,
    key: &str,
    val: String,
) {
    match key {
        "cc.alias" => st.alias = val,
        "cc.tag" => st.tag = val,
        "cc.placeholder" => st.placeholder = val,
        "cc.tab_index" => st.tab_index_text = val,
        "cc.item_display" => st.item_display_input = val,
        "cc.item_value" => st.item_value_input = val,
        "cc.date_format" => st.date_format = val,
        "cc.date_locale" => st.date_locale = val,
        "cc.picture_path" => st.picture_path = val,
        "cc.picture_alt" => st.picture_alt = val,
        "cc.val_min" => st.val_min_text = val,
        "cc.val_max" => st.val_max_text = val,
        "cc.val_pattern" => st.val_pattern = val,
        "cc.val_message" => st.val_message = val,
        "cc.sample" => st.sample_value = val,
        _ => {}
    }
}

pub(super) fn sync_font_inputs(
    ws: &mut AppWorkspaceView,
    st: formatting_dialogs::FontDialogState,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    sync_input_pair(ws, "font.family", &st.family, "Calibri", window, cx);
    sync_input_pair(ws, "font.size", &st.size_pt_text, "11 pt", window, cx);
    sync_input_pair(
        ws,
        "font.letter_spacing",
        &st.letter_spacing_text,
        "0 pt",
        window,
        cx,
    );
    sync_input_pair(ws, "font.position", &st.position_text, "0 pt", window, cx);
    sync_input_pair(ws, "font.color", &st.color_hex, "auto", window, cx);
    sync_input_pair(
        ws,
        "font.char_scale",
        &st.char_scale_pct_text,
        "100%",
        window,
        cx,
    );
    sync_input_pair(
        ws,
        "font.kerning_min",
        &st.kerning_min_pt_text,
        "0 pt",
        window,
        cx,
    );
    ws.dialog_host.font = st;
}
