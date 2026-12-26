use super::*;

pub(super) fn sync_input_to_dialog_state(
    view: &mut AppWorkspaceView,
    key: &str,
    val: String,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let locale = view.state.session.locale();
    let mut refresh_font_caps = false;
    let mut refresh_compress_preview = false;
    let h = &mut view.dialog_host;
    match key {
        "cp.hex" | "cp.r" | "cp.g" | "cp.b" | "cp.h" | "cp.s" | "cp.l" => {
            color_picker::apply_color_picker_input_change(view, key, &val, window, cx);
            return;
        }
        library_rename_dialog::SEARCH_INPUT_KEY => {
            h.library_rename.options.search = val;
            h.library_rename.recompute();
            cx.notify();
            return;
        }
        library_rename_dialog::REPLACE_INPUT_KEY => {
            h.library_rename.options.replace = val;
            h.library_rename.recompute();
            cx.notify();
            return;
        }
        rename_workspace_dialog::NAME_INPUT_KEY => {
            h.rename_workspace.name = val;
            h.rename_workspace.validation_error = None;
            cx.notify();
            return;
        }
        "font.family" => {
            h.font.family = val;
            refresh_font_caps = true;
        }
        "font.size" => h.font.size_pt_text = val,
        "font.letter_spacing" => h.font.letter_spacing_text = val,
        "font.position" => h.font.position_text = val,
        "font.color" => h.font.color_hex = val,
        "font.char_scale" => h.font.char_scale_pct_text = val,
        "font.kerning_min" => h.font.kerning_min_pt_text = val,
        "para.left" => h.paragraph.left_indent_pt_text = val,
        "para.right" => h.paragraph.right_indent_pt_text = val,
        "para.special" => h.paragraph.special_by_pt_text = val,
        "para.before" => h.paragraph.space_before_pt_text = val,
        "para.after" => h.paragraph.space_after_pt_text = val,
        "para.line" => h.paragraph.line_value_text = val,
        "para.font_family" => {
            h.paragraph.font.family = val;
            h.paragraph.font_dirty = true;
        }
        "para.font_size" => {
            h.paragraph.font.size_pt_text = val;
            h.paragraph.font_dirty = true;
        }
        "para.font_ls" => {
            h.paragraph.font.letter_spacing_text = val;
            h.paragraph.font_dirty = true;
        }
        "para.font_pos" => {
            h.paragraph.font.position_text = val;
            h.paragraph.font_dirty = true;
        }
        "para.font_color" => {
            h.paragraph.font.color_hex = val;
            h.paragraph.font_dirty = true;
        }
        "para.bdr_width" => {
            if let Ok(pt) = eval_length_pt(&val, LengthUnit::Pt)
                && pt.is_finite()
                && pt >= 0.125
            {
                h.paragraph.borders.width_eighths_pt = (pt * 8.0).round().clamp(1.0, 255.0) as u32;
                h.paragraph.borders_dirty = true;
            }
        }
        "para.bdr_color" => {
            h.paragraph.borders.color_hex = val;
            h.paragraph.borders_dirty = true;
        }
        "para.bdr_shading" => {
            h.paragraph.borders.shading_fill_hex = val;
            h.paragraph.borders_dirty = true;
        }
        "para.tab_pos" => h.paragraph.tabs.position_pt_text = val,
        "para.tab_default" => {
            h.paragraph.default_tab_stop_text = val;
            h.paragraph.default_tab_stop_dirty = true;
        }
        "para.pad_top" => {
            h.paragraph.pad_top_pt_text = val;
            h.paragraph.paddings_dirty = true;
        }
        "para.pad_bottom" => {
            h.paragraph.pad_bottom_pt_text = val;
            h.paragraph.paddings_dirty = true;
        }
        "para.pad_left" => {
            h.paragraph.pad_left_pt_text = val;
            h.paragraph.paddings_dirty = true;
        }
        "para.pad_right" => {
            h.paragraph.pad_right_pt_text = val;
            h.paragraph.paddings_dirty = true;
        }
        "tabs.pos" => h.tabs.position_pt_text = val,
        "borders.width" => {
            if let Ok(pt) = eval_length_pt(&val, LengthUnit::Pt)
                && pt.is_finite()
                && pt >= 0.125
            {
                h.borders.width_eighths_pt = (pt * 8.0).round().clamp(1.0, 255.0) as u32;
            }
        }
        "borders.color" => h.borders.color_hex = val,
        "borders.shading" => h.borders.shading_fill_hex = val,
        "page_borders.width" => {
            if let Ok(pt) = eval_length_pt(&val, LengthUnit::Pt)
                && pt.is_finite()
                && pt >= 0.125
            {
                h.page_borders.width_eighths_pt = (pt * 8.0).round().clamp(1.0, 255.0) as u32;
            }
        }
        "page_borders.color" => h.page_borders.color_hex = val,
        "page_borders.space" => h.page_borders.space_pt_text = val,
        "page.width" => {
            h.page_setup.width_in_text = val;
            h.page_setup.preset = "custom".to_owned();
        }
        "page.height" => {
            h.page_setup.height_in_text = val;
            h.page_setup.preset = "custom".to_owned();
        }
        "page.m_top" => h.page_setup.margin_top_in_text = val,
        "page.m_bottom" => h.page_setup.margin_bottom_in_text = val,
        "page.m_left" => h.page_setup.margin_left_in_text = val,
        "page.m_right" => h.page_setup.margin_right_in_text = val,
        "page.gutter" => h.page_setup.gutter_text = val,
        "page.cols_count" => h.page_setup.columns_count_text = val,
        "page.cols_space" => h.page_setup.columns_space_text = val,
        "table.width" => {
            h.table_props.table_width_pt_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.cell_fill" => h.table_props.cell_fill_hex = val,
        "table.col_widths" => h.table_props.column_widths_pt_text = val,
        "table.indent" => {
            h.table_props.table_indent_pt_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.cell_spacing" => {
            h.table_props.cell_spacing_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.def_mar_top" => {
            h.table_props.def_mar_top_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.def_mar_left" => {
            h.table_props.def_mar_left_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.def_mar_bottom" => {
            h.table_props.def_mar_bottom_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.def_mar_right" => {
            h.table_props.def_mar_right_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.row_height" => {
            h.table_props.row_height_text = val;
            h.table_props.row_dirty = true;
        }
        "table.col_width" => {
            h.table_props.col_width_text = val;
            h.table_props.col_dirty = true;
        }
        "table.cell_width" => {
            h.table_props.cell_width_text = val;
            h.table_props.cell_dirty = true;
        }
        "table.cell_mar_top" => {
            h.table_props.cell_mar_top_text = val;
            h.table_props.cell_dirty = true;
        }
        "table.cell_mar_left" => {
            h.table_props.cell_mar_left_text = val;
            h.table_props.cell_dirty = true;
        }
        "table.cell_mar_bottom" => {
            h.table_props.cell_mar_bottom_text = val;
            h.table_props.cell_dirty = true;
        }
        "table.cell_mar_right" => {
            h.table_props.cell_mar_right_text = val;
            h.table_props.cell_dirty = true;
        }
        "table.pos_x" => {
            h.table_props.pos_x_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.pos_y" => {
            h.table_props.pos_y_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.pos_top" => {
            h.table_props.pos_dist_top_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.pos_left" => {
            h.table_props.pos_dist_left_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.pos_bottom" => {
            h.table_props.pos_dist_bottom_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.pos_right" => {
            h.table_props.pos_dist_right_text = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.alt_title" => {
            h.table_props.alt_title = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.alt_description" => {
            h.table_props.alt_description = val;
            h.table_props.advanced_table_dirty = true;
        }
        "table.insert_cols" => h.insert_table.cols_text = val,
        "table.insert_rows" => h.insert_table.rows_text = val,
        "table.insert_width" => {
            h.insert_table.width_pt_text = val;
            h.insert_table_error = None;
        }
        "table.split_cols" => h.split_cell.cols_text = val,
        "table.split_rows" => h.split_cell.rows_text = val,
        "table.formula_expr" => {
            h.table_formula.formula_text = val;
            h.table_formula.validation_error = None;
            h.table_formula.refresh_preview(&view.state.session);
        }
        "table.formula_format" => {
            h.table_formula.number_format = val;
            h.table_formula.validation_error = None;
            h.table_formula.refresh_preview(&view.state.session);
        }
        "table.convert_custom_sep" => {
            h.convert_text_table.custom_char_text = val;
            h.convert_text_table.validation_error = None;
            if !h.convert_text_table.table_to_text {
                h.convert_text_table.sync_auto_columns_and_preview();
                let cols_s = h.convert_text_table.column_count_text.clone();
                view.dialog_host
                    .set_input_text("table.convert_cols", &cols_s, window, cx);
            }
        }
        "table.convert_cols" => {
            h.convert_text_table.column_count_text = val;
            h.convert_text_table.validation_error = None;
            h.convert_text_table.recompute_preview();
        }
        "image.width" => {
            if !h.syncing_image_dimensions
                && let Some(paired_h) = h.image.on_width_text_changed(val)
            {
                view.dialog_host
                    .set_paired_image_dimension("image.height", &paired_h, window, cx);
            }
        }
        "image.height" => {
            if !h.syncing_image_dimensions
                && let Some(paired_w) = h.image.on_height_text_changed(val)
            {
                view.dialog_host
                    .set_paired_image_dimension("image.width", &paired_w, window, cx);
            }
        }
        "image.rot" => h.image.rotation_deg_text = val,
        "image.crop_l" => h.image.crop_left_pct_text = val,
        "image.crop_t" => h.image.crop_top_pct_text = val,
        "image.crop_r" => h.image.crop_right_pct_text = val,
        "image.crop_b" => h.image.crop_bottom_pct_text = val,
        "image.alt" => h.image.alt_text = val,
        "image.title" => h.image.title = val,
        "image.link" => h.image.hyperlink = val,
        "compress.quality" => {
            h.compress_image.jpeg_quality_text = val;
            h.compress_image.validation_error = None;
            refresh_compress_preview = true;
        }
        "compress.custom_ppi" => {
            h.compress_image.custom_ppi_text = val;
            h.compress_image.validation_error = None;
            refresh_compress_preview = true;
        }
        "shape.fill_hex" => {
            h.shape_properties.fill_hex_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.stroke_hex" => {
            h.shape_properties.stroke_hex_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.stroke_width" => {
            h.shape_properties.stroke_width_pt_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.body_text" => {
            h.shape_properties.body_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.margin_l" => {
            h.shape_properties.margin_left_pt_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.margin_t" => {
            h.shape_properties.margin_top_pt_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.margin_r" => {
            h.shape_properties.margin_right_pt_text = val;
            h.shape_properties.validation_error = None;
        }
        "shape.margin_b" => {
            h.shape_properties.margin_bottom_pt_text = val;
            h.shape_properties.validation_error = None;
        }
        "smartart.node_label" => apply_smartart_label_edit(view, val, cx),
        "barcode.payload" | "barcode.fg_hex" | "barcode.bg_hex" | "barcode.width"
        | "barcode.height" => apply_barcode_text_edit(view, key, val, cx),
        "media_ole.ole_path" => {
            h.media_ole.ole_path = val;
            h.media_ole.validation_error = None;
        }
        "media_ole.media_path" => {
            h.media_ole.media_path = val;
            h.media_ole.validation_error = None;
        }
        "media_ole.poster_path" => {
            h.media_ole.poster_path = val;
            h.media_ole.validation_error = None;
        }
        "media_ole.online_url" => {
            h.media_ole.online_url = val;
            h.media_ole.validation_error = None;
        }
        "media_ole.label" => {
            h.media_ole.display_label = val;
            h.media_ole.validation_error = None;
        }
        "cc.sample"
            if h.content_control.validation_kind
                == formatting_dialogs::ContentControlValidationKind::ZipCode
                && h.content_control.postal_country.is_some() =>
        {
            let formatted = h
                .content_control
                .postal_country
                .map(|c| c.format(&val))
                .unwrap_or_else(|| val.clone());
            if formatted != val {
                h.set_input_text("cc.sample", &formatted, window, cx);
            }
            apply_content_control_input(&mut h.content_control, "cc.sample", formatted);
            h.content_control.validation_error = None;
        }
        k if k.starts_with("cc.") => {
            apply_content_control_input(&mut h.content_control, k, val);
            h.content_control.validation_error = None;
        }
        "hyperlink.text" => h.hyperlink.text = val,
        "hyperlink.url" => h.hyperlink.url = val,
        "hyperlink.anchor" => h.hyperlink.anchor = val,
        "hyperlink.tip" => h.hyperlink.tooltip = val,
        "bookmark.name" => h.bookmark.name = val,
        "equation.text" => apply_equation_text_edit(view, val, cx),
        "watermark.text" => h.watermark.text = val,
        "watermark.font" => h.watermark.font_family = val,
        "watermark.color" => h.watermark.color_hex = val,
        "watermark.pic_path" => h.watermark.picture_path = val,
        "watermark.pic_scale" => h.watermark.picture_scale_pct = val,
        "dropcap.font" => h.drop_cap.font_family = val,
        "dropcap.lines" => h.drop_cap.lines_text = val,
        "dropcap.chars" => h.drop_cap.char_count_text = val,
        "dropcap.distance" => h.drop_cap.distance_pt_text = val,
        "ln.start" => h.line_numbers.start_at_text = val,
        "ln.count_by" => h.line_numbers.count_by_text = val,
        "ln.distance" => h.line_numbers.from_text_pt_text = val,
        "ml.lvl_text" => {
            h.multilevel_list.lvl_text_input = val;
            h.multilevel_list.flush_active_level_inputs();
        }
        "ml.start" => {
            h.multilevel_list.start_at_text = val;
            h.multilevel_list.flush_active_level_inputs();
        }
        "ml.left" => {
            h.multilevel_list.left_indent_pt_text = val;
            h.multilevel_list.flush_active_level_inputs();
        }
        "ml.hanging" => {
            h.multilevel_list.hanging_indent_pt_text = val;
            h.multilevel_list.flush_active_level_inputs();
        }
        "ml.style_name" => h.multilevel_list.list_style_name = val,
        "cap.custom_label" => {
            h.caption.custom_label = val;
            cx.notify();
        }
        "cap.text" => {
            h.caption.caption_text = val;
            cx.notify();
        }
        "mark_index.main" => {
            h.mark_index_entry.main_entry = val;
            h.mark_index_entry.validation_error = None;
        }
        "mark_index.sub" => {
            h.mark_index_entry.sub_entry = val;
            h.mark_index_entry.validation_error = None;
        }
        "mark_index.cross_ref" => {
            h.mark_index_entry.cross_ref_text = val;
            h.mark_index_entry.validation_error = None;
        }
        "mark_toc.entry" => {
            h.mark_toc_entry.entry_text = val;
            h.mark_toc_entry.validation_error = None;
        }
        "mark_toc.identifier" => {
            h.mark_toc_entry.identifier = val;
            h.mark_toc_entry.validation_error = None;
        }
        "index.columns" => {
            h.insert_index.columns_text = val;
            h.insert_index.validation_error = None;
            h.insert_index.recompute_preview();
        }
        k if k.starts_with("bib.") => {
            formatting_dialogs::apply_manage_sources_input(&mut h.manage_sources, k, val);
            cx.notify();
        }
        "cite.search" => {
            h.insert_citation.search_query = val;
            h.insert_citation.validation_error = None;
            cx.notify();
        }
        "cite.pages" => {
            h.insert_citation.pages = val;
            h.insert_citation.validation_error = None;
            cx.notify();
        }
        "find.query"
        | "find.replace"
        | "find.comment_author"
        | "find.fmt_font"
        | "find.fmt_size"
        | "find.fmt_color"
        | "find.rep_font"
        | "find.rep_size"
        | "find.rep_color" => apply_find_text_edit(&mut h.find_replace, key, val),
        "style.new_name" => h.new_style.name = val,
        "style.new_id" => h.new_style.style_id = val,
        "style.new_font" => h.new_style.font_family = val,
        "style.new_size" => h.new_style.font_size_pt = val,
        "style.new_color" => h.new_style.color_hex = val,
        "style.new_before" => h.new_style.space_before_pt = val,
        "style.new_after" => h.new_style.space_after_pt = val,
        k if k.starts_with("style_fmt.") => {
            style_format_editors::apply_style_fmt_input(h, k, val, cx);
        }
        "style.new_parent_search" => {
            h.new_style.parent_search_query = val;
            cx.notify();
        }
        "style.new_next_search" => {
            h.new_style.next_style_search_query = val;
            cx.notify();
        }
        "style.mod_name" => h.modify_style.name = val,
        "style.mod_font" => h.modify_style.font_family = val,
        "style.mod_size" => h.modify_style.font_size_pt = val,
        "style.mod_color" => h.modify_style.color_hex = val,
        "style.mod_before" => h.modify_style.space_before_pt = val,
        "style.mod_after" => h.modify_style.space_after_pt = val,
        "style.mod_search" => {
            h.modify_style.style_search_query = val;
            cx.notify();
        }
        "style.mod_base_search" => {
            h.modify_style.based_on_search_query = val;
            cx.notify();
        }
        "style.mod_next_search" => {
            h.modify_style.next_style_search_query = val;
            cx.notify();
        }
        "style.rename" => h.manage_styles.rename_text = val,
        "tstyle.fill" => h.table_style.cell_fill_hex = val,
        "tstyle.tbl_fill" => h.table_style.tbl_fill_hex = val,
        "tstyle.border_color" => h.table_style.border_color_hex = val,
        "tstyle.text_color" => h.table_style.text_color_hex = val,
        "tstyle.row_band" => h.table_style.row_band_size_text = val,
        "tstyle.col_band" => h.table_style.col_band_size_text = val,
        "tstyle.new_name" => h.table_style.new_style_name = val,
        "proof.replacement" => h.spelling.replacement_text = val,
        "compliance.replacement" => {
            h.compliance_correct.replacement_text = val;
            h.compliance_correct.error_message = None;
        }
        "thesaurus.query" => {
            h.thesaurus.query_text = val;
            h.thesaurus.validation_error = None;
        }
        "hyph.zone" | "hyph.consecutive" | "hyph.min_word" | "hyph.min_leading"
        | "hyph.min_trailing" | "hyph.ws_min" | "hyph.ws_desired" | "hyph.ws_max" => {
            apply_hyphenation_text_edit(&mut h.hyphenation, key, val);
            cx.notify();
        }
        "lang.primary" => {
            h.language.lang = val;
            if h.language.pending_template_switch.take().is_some() {
                cx.notify();
            }
        }
        "lang.east_asia" => h.language.east_asia = val,
        "lang.bidi" => h.language.bidi = val,
        "print.range" => {
            let cat = catalog(view.state.session.locale());
            if apply_print_text_edit(&mut h.print, key, val, cat) {
                view.refresh_print_dialog_preview(window, cx);
            }
        }
        "print.copies" => {
            let cat = catalog(view.state.session.locale());
            let _ = apply_print_text_edit(&mut h.print, key, val, cat);
            cx.notify();
        }
        "compare.orig" | "compare.rev" | "compare.author" => {
            apply_compare_text_edit(&mut h.compare, key, val);
            cx.notify();
        }
        "merge.base"
        | "merge.ours"
        | "merge.theirs"
        | "merge.ours_author"
        | "merge.theirs_author" => {
            apply_merge_text_edit(&mut h.merge, key, val);
            cx.notify();
        }
        "redact.search" => {
            h.redaction.search_term = val;
            h.redaction.validation_error = None;
            h.redaction.status_message = None;
        }
        "redact.rect_page" => {
            h.redaction.rect_page = val;
            h.redaction.validation_error = None;
            h.redaction.status_message = None;
        }
        "redact.rect_x" => {
            h.redaction.rect_x_pt = val;
            h.redaction.validation_error = None;
            h.redaction.status_message = None;
        }
        "redact.rect_y" => {
            h.redaction.rect_y_pt = val;
            h.redaction.validation_error = None;
            h.redaction.status_message = None;
        }
        "redact.rect_w" => {
            h.redaction.rect_width_pt = val;
            h.redaction.validation_error = None;
            h.redaction.status_message = None;
        }
        "redact.rect_h" => {
            h.redaction.rect_height_pt = val;
            h.redaction.validation_error = None;
            h.redaction.status_message = None;
        }
        "version.save_label" => {
            h.save_named_version.label = val;
            h.save_named_version.validation_error = None;
        }
        "settings.ui_scale" => {
            h.settings.ui_scale_pct_text = val;
            h.settings.validation_error = None;
            cx.notify();
        }
        "settings.grid_spacing" => {
            h.settings.grid_spacing_pt_text = val;
            h.settings.validation_error = None;
        }
        "settings.baseline_step" => {
            h.settings.baseline_step_pt_text = val;
            h.settings.validation_error = None;
        }
        "settings.author" => h.settings.reviewer_author = val,
        "settings.dict_word" => {
            h.settings.new_dict_word = val;
            h.settings.validation_error = None;
        }
        "settings.keyboard_search" => {
            h.settings.keyboard_search_query = val;
            h.settings.ensure_valid_keyboard_selection(
                crate::keymap_bridge::current_key_platform(),
                catalog(locale),
            );
            h.settings.validation_error = None;
            cx.notify();
        }
        "settings.lt_endpoint" => {
            h.settings.languagetool_endpoint = val;
            h.settings.languagetool_test_status = None;
            h.settings.validation_error = None;
        }
        "settings.lt_timeout" => {
            h.settings.languagetool_timeout_ms_text = val;
            h.settings.languagetool_test_status = None;
            h.settings.validation_error = None;
        }
        "sym.search" => {
            h.insert_symbol.search_query = val;
            if let Some(first) = h.insert_symbol.filtered_entries().first() {
                h.insert_symbol.selected_glyph = first.glyph.to_owned();
            }
            h.insert_symbol.validation_error = None;
            cx.notify();
        }
        "goto.value" => {
            h.go_to_last_values.insert(h.go_to.target_kind, val.clone());
            h.go_to.input_text = val;
            h.go_to.validation_error = None;
        }
        "docprops.title" => {
            h.document_properties.title = val;
            h.document_properties.validation_error = None;
        }
        "docprops.subject" => {
            h.document_properties.subject = val;
            h.document_properties.validation_error = None;
        }
        "docprops.author" => {
            h.document_properties.author = val;
            h.document_properties.validation_error = None;
        }
        "docprops.category" => {
            h.document_properties.category = val;
            h.document_properties.validation_error = None;
        }
        "docprops.keywords" => {
            h.document_properties.keywords = val;
            h.document_properties.validation_error = None;
        }
        "docprops.description" => {
            h.document_properties.description = val;
            h.document_properties.validation_error = None;
        }
        "docprops.first_page_number" => {
            h.document_properties.first_page_number_text = val;
            h.document_properties.validation_error = None;
        }
        "docprops.custom_name" => {
            h.document_properties.custom_new_name = val;
            h.document_properties.validation_error = None;
        }
        "docprops.custom_value" => {
            h.document_properties.custom_new_value = val;
            h.document_properties.validation_error = None;
        }
        "docprops.edition.0" => {
            if let Some(f) = h.document_properties.edition_extra_fields.get_mut(0) {
                f.value = val;
                h.document_properties.validation_error = None;
            }
        }
        "docprops.edition.1" => {
            if let Some(f) = h.document_properties.edition_extra_fields.get_mut(1) {
                f.value = val;
                h.document_properties.validation_error = None;
            }
        }
        "docprops.edition.2" => {
            if let Some(f) = h.document_properties.edition_extra_fields.get_mut(2) {
                f.value = val;
                h.document_properties.validation_error = None;
            }
        }
        "batch_export.dir" => {
            h.batch_export.output_dir = val;
            h.batch_export.validation_error = None;
        }
        "font_viewer.sample" => {
            h.font_viewer.sample_text = val;
            cx.notify();
        }
        "mail_merge.output_path" => {
            h.mail_merge.output_path = val;
            h.mail_merge.error_message = None;
            cx.notify();
        }
        "mail_merge.odbc_conn" => {
            h.mail_merge.odbc_conn = val;
            h.mail_merge.error_message = None;
            h.mail_merge.status_message = None;
            cx.notify();
        }
        "mail_merge.odbc_query" => {
            h.mail_merge.odbc_query = val;
            h.mail_merge.error_message = None;
            h.mail_merge.status_message = None;
            cx.notify();
        }
        "master_template.path" => {
            h.master_apply_template.template_path = val;
            h.master_apply_template.validation_error = None;
            h.master_apply_template.status_summary = None;
            cx.notify();
        }
        k if k.starts_with("convert_master.") => {
            let _ = convert_master_dialog::apply_convert_master_text_edit(
                &mut h.convert_master,
                k,
                val,
            );
        }
        k if k.starts_with("edition.field.") => {
            if let Some(slot) = edition_action_dialog::EDITION_ACTION_INPUT_KEYS
                .iter()
                .position(|&input| input == k)
            {
                h.edition_action.set_text_slot(slot, val);
                cx.notify();
            }
        }
        "about.license_paste" => {
            h.about.license_paste_text = val;
            h.about.error_message = None;
        }
        _ => {}
    }
    if refresh_font_caps {
        view.dialog_host
            .font
            .refresh_capabilities(&mut view.state.session);
    }
    if refresh_compress_preview {
        view.dialog_host
            .compress_image
            .refresh_preview(&view.state.session);
    }
    if key_triggers_live_preview(key) {
        cx.notify();
    }
}

pub(super) fn apply_hyphenation_text_edit(
    h: &mut proofing_templates::HyphenationDialogState,
    key: &str,
    val: String,
) {
    match key {
        "hyph.zone" => h.zone_pt_text = val,
        "hyph.consecutive" => h.consecutive_limit_text = val,
        "hyph.min_word" => h.min_word_length_text = val,
        "hyph.min_leading" => h.min_leading_chars_text = val,
        "hyph.min_trailing" => h.min_trailing_chars_text = val,
        "hyph.ws_min" => h.word_spacing_min_text = val,
        "hyph.ws_desired" => h.word_spacing_desired_text = val,
        "hyph.ws_max" => h.word_spacing_max_text = val,
        _ => {}
    }
    h.validation_error = None;
}

pub(super) fn key_triggers_live_preview(key: &str) -> bool {
    key.starts_with("font.")
        || key.starts_with("para.")
        || key.starts_with("borders.")
        || key.starts_with("page.")
        || key.starts_with("dropcap.")
        || key.starts_with("ln.")
        || key.starts_with("table.formula_")
        || key.starts_with("table.convert_")
        || key.starts_with("style.new_")
        || key.starts_with("style.mod_")
        || key.starts_with("find.fmt_")
        || key.starts_with("find.rep_")
        || key.starts_with("compress.")
        || key.starts_with("cc.")
        || key == "index.columns"
        || key.starts_with("convert_master.")
}
