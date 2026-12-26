//! Table, hyperlink, bookmark, field, equation, TOC, furniture, SDT, form, and drawing commands.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use rocx_contracts::{
    BarcodeSymbology, CitationStyle, EngineError, FormValidationRule, ImageColorMode,
    ImageCompressionFormat, ImageCompressionPreset, NodeId, PartId, QrErrorCorrection,
    ShapePresetKind, ShapeStrokeDash, SmartArtColorPalette, SmartArtLayoutKind, TableSortDirection,
    TableSortType, TextTableSeparator, sanitize_hyperlink_url,
};
use rocx_io::{FormatId, ImportOptions, TemplateOpenMode};
use rocx_layout::{
    CaretPosition, CollectedCaptionEntry, CollectedTocEntry, CropRectFraction, DocumentLayout,
    FieldKind, IndexSpec, build_alphabetical_index_entries, fields::parse_field_instruction,
    fit_image_size_to_bounds_pt, format_index_paragraphs, parse_index_spec, parse_toc_spec,
    probe_image_natural_size_pt, resolve_section_content_size_pt,
};
use rocx_paint_ir::{ImageCompressionOptions, PaintError, compress_raster_image};
use rocx_store::{
    BarcodeSpec, BibAuthor, BibSource, BibSourceType, BibliographyStore, CaptionPosition,
    ChartAxisBoundsUpdate, ChartAxisTarget, ChartLegendPos, ChartPlotKind, ChartSeriesUpdate,
    ChartSummary, CompiledIndexParagraph, CompressedImageTarget, ContentControlKind,
    ContentControlListItem, ContentControlLock, ContentControlSummary, ContentControlValue,
    DocumentProtectionEdit, DrawingAnchorSpec, DrawingCrop, DrawingPositionSpec, DrawingWrap,
    DrawingWrapText, EmbeddedMediaSpec, EmbeddedObjectKind, EmbeddedObjectSummary,
    EmbeddedObjectUpdateSpec, EquationInput, ExpandedSubdocProjection, HeaderFooterKind,
    HeaderFooterType, HistoryGroup, HorizontalAlign, HorizontalPlacement, HorizontalRelativeFrom,
    IndexEntrySpec, LegacyFormFieldKind, LegacyFormFieldSpec, LifecycleOp,
    MAX_EMBEDDED_OBJECT_BYTES, MAX_MASTER_AGGREGATE_BYTES, MAX_MASTER_SUBDOCS, MAX_SMARTART_DEPTH,
    MasterSplitSpec, MediaPosterImage, NodeKind, NoteKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, PackageKind, PageFieldKind, PartIndex, SectionBreakType, SectionPageSetupSpec,
    ShapeInsertSpec, ShapeSummary, ShapeTextInsets, ShapeUpdateSpec, ShapeVerticalAnchor,
    SmartArtNode, SmartArtNodeRole, SmartArtSpec, StoreRejection, StoryScope, TableAlignment,
    TableBorderEdge, TableBorderWrite, TableCellHorizontalAlignment, TableCellMarginsSpec,
    TableCellVerticalAlignment, TableFloatingPositionSpec, TableLookSpec, TableRowHeightRule,
    TableSortKey, TableSortSpec, TableWidthUnit, TargetMode, TemplateApplyOptions, TocEntry,
    TransactionOptions, TreeDocOp, TreePackageStore, VerticalAlign, VerticalPlacement,
    VerticalRelativeFrom, WatermarkSpec, XmlNamespace, apply_template_package_with_options,
    assemble_master_document, build_master_document_from_splits, collapse_expanded_master_package,
    decode_subdoc_target_to_path, ec_level_id_str, encode_subdoc_target_uri,
    extract_blocks_to_subdocument_package, extract_embedded_object_bytes_in_part,
    format_bibliography_entry, format_inline_citation, inline_sdt_at_utf16, inline_sdt_start_utf16,
    is_bibliography_sdt_updatable, is_drawing_editable, is_field_updatable, is_index_sdt_updatable,
    is_inline_unit_atom, is_paragraph_forms_protected, is_table_formula_updatable,
    is_toc_sdt_updatable, list_embedded_objects, list_master_subdocs, list_styles,
    master_doc::package_expanded_bytes, merge_subdoc_packages,
    merge_subdocs_into_master_with_spans, normalize_hex_rgb, omml_to_latex,
    ops::find_element_in_part, package_has_subdocs, paragraph_has_revision_markup,
    paragraph_touches_revision_span, parse_ec_level_str, parse_symbology_str,
    project_final_paragraph_text, read_barcode_spec, read_bibliography_from_package,
    read_chart_summary, read_document_protection, read_drawing_effects,
    read_embedded_object_summary, read_section_hf_state, read_shape_summary, read_smartart_spec,
    read_tracking_settings, section_anchor_paragraph, serialize_ooxml_element,
    sort_bibliography_sources, symbology_id_str, validate_subdoc_target_path,
};
use rocx_store::{
    REL_TYPE_FOOTER, REL_TYPE_HEADER, list_document_content_controls, ops::sdt::is_signature_sdt,
};
use serde_json::{Value, json};

use super::formatting::{is_xml_safe, validate_hex_or_auto, validate_hex_rgb};
use super::io_ops::write_document_bytes;
use super::{
    RegisteredCommand, check_paragraphs_unprotected, check_selection_editable, enabled_state,
    ensure_selection_editable, is_node_content_locked, localized_disabled, localized_reason,
    obj_or_empty, opt_bool, opt_f64, opt_i32, opt_i64, opt_node_id, opt_node_id_list, opt_str,
    opt_u32, opt_u64, opt_usize, parse_double_opt_str, read_bounded_file, register_cmd,
    reject_unknown_keys, req_i32, req_i64, req_str, req_usize, resolve_read_str, resolve_write_str,
    story_part, story_part_and_id, u32_to_usize,
};
use crate::error::CommandError;
use crate::selection::DocumentSelection;
use crate::session::EditorSession;

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_table_commands(entries);
    register_insert_commands(entries);
    register_image_commands(entries);
    register_shape_commands(entries);
    register_smartart_commands(entries);
    register_chart_commands(entries);
    register_barcode_commands(entries);
    register_media_ole_commands(entries);
    register_bibliography_commands(entries);
    register_zotero_commands(entries);
    register_master_commands(entries);
}

mod master;
use self::master::{
    active_body_block_from_selection, check_master_writable, ensure_docx_extension,
    init_master_ancestors, join_decoded_relative_components, load_one_subdoc_checked,
    load_one_subdoc_with_meta, register_master_commands, resolve_subdoc_candidate_path,
    serialize_subdoc_entries, unlock_compiled_export_session,
};

mod master_compile_book;
use self::master_compile_book::{
    allocate_fresh_subdoc_rel_id, block_first_heading_text, exec_master_collapse_subdocuments,
    exec_master_compile_book, exec_master_expand_subdocuments, exec_master_set_subdocument_lock,
    insert_boundary_break_in_cloned_pkg, resolve_subdoc_write_target_and_uri,
};
pub(crate) use self::master_compile_book::{is_reserved_dos_stem, sanitize_subdoc_filename_stem};

mod master_merge_subdocuments;
use self::master_merge_subdocuments::{
    can_master_convert_to_master, exec_master_create_subdocument, exec_master_merge_subdocuments,
    exec_master_split_subdocument, parse_master_folder_layout,
};

mod master_template_all;
use self::master_template_all::{
    can_master_apply_template_to_all, exec_master_apply_template_to_all,
    exec_master_convert_to_master,
};

mod commands;
use self::commands::{
    register_barcode_commands, register_bibliography_commands, register_chart_commands,
    register_image_commands, register_insert_commands, register_media_ole_commands,
    register_shape_commands, register_smartart_commands, register_table_commands,
};

mod table;
pub(crate) use self::table::package_has_any_picture_drawing;
use self::table::{
    can_always_hf_state, can_body_only_note, can_body_only_toc, can_compress_images, can_drawing,
    can_edit_bib_lifecycle, can_edit_sdt, can_edit_sel, can_form_design_mode, can_in_table,
    can_merge_cells, can_picture_drawing, can_toggle_form_control, exec_table_cell_align,
    exec_table_cell_borders, exec_table_cell_fill, exec_table_col_widths, exec_table_delete_col,
    exec_table_delete_row, exec_table_insert, exec_table_insert_col, exec_table_insert_row,
    exec_table_merge_cells, exec_table_properties, exec_table_split_cell,
    parse_floating_pos_double_opt, parse_h_align_opt, parse_look_obj, parse_margins_double_opt,
    parse_margins_obj, parse_table_align_double_opt, parse_table_width_pair,
    parse_v_align_double_opt,
};

mod table_advanced_properties;
use self::table_advanced_properties::{
    check_target_node_editable, exec_table_advanced_properties, exec_table_cell_properties,
    exec_table_column_properties, exec_table_distribute_columns, exec_table_distribute_rows,
    exec_table_formula, exec_table_refresh_formulas, exec_table_row_height,
    exec_table_row_properties, exec_table_sort, parse_text_table_separator,
};

mod hyperlink;
use self::hyperlink::{
    caption_label_seq_end_utf16, exec_convert_table_to_text, exec_convert_text_to_table,
    exec_delete_bookmark, exec_equation_inspect, exec_equation_update, exec_insert_bookmark,
    exec_insert_equation, exec_insert_hyperlink, exec_insert_page_field, exec_insert_toc,
    exec_remove_equation, exec_remove_hyperlink, inline_unit_len, paragraph_bookmark_utf16_limit,
};

mod cross_reference;
use self::cross_reference::{
    exec_insert_cross_reference, exec_insert_index, exec_insert_mark_index_entry,
    exec_insert_mark_tc_entry, project_final_paragraph_text_nodes,
};

mod scan_body_para;
use self::scan_body_para::{
    collect_bibliography_sdt_ops, collect_body_xe_ops_for_rules, collect_index_sdt_ops,
    exec_index_apply_concordance, extract_sdt_toc_instruction,
    format_bibliography_entries_from_store, table_has_formula_field,
};
#[cfg(test)]
use self::scan_body_para::{extract_sdt_field_instruction_by_kw, is_index_sdt_elem};

mod refresh_all_fields;
pub use self::refresh_all_fields::active_header_footer_section_index;
pub(crate) use self::refresh_all_fields::active_hf_section_and_slot;
#[cfg(test)]
use self::refresh_all_fields::commit_per_story_field_ops;
use self::refresh_all_fields::{
    append_text_children, exec_design_page_color, exec_fields_update_all, exec_header_footer_state,
    exec_insert_header_footer, exec_insert_watermark, refresh_all_fields_in_session,
    resolve_special_or_settled_field,
};

mod control_summary_json;
use self::control_summary_json::{
    exec_form_design_mode, exec_form_list_controls, exec_form_next_field, exec_form_prev_field,
    exec_form_remove_control, exec_form_set_properties, exec_form_toggle_checkbox,
    exec_form_validate_all, exec_insert_content_control, exec_insert_endnote, exec_insert_footnote,
    exec_set_content_control_value, resolve_story_and_part_matching, resolve_story_for_sdt,
    story_scope_for_part_id,
};

mod image;
pub(crate) use self::image::delete_selected_drawing_or_embedded_op;
use self::image::{
    exec_duplicate_repeating_section_item, exec_image_crop, exec_image_delete, exec_image_insert,
    exec_image_metadata, exec_image_opacity, exec_image_position, exec_image_replace,
    exec_image_resize, exec_image_transform, exec_image_wrap, exec_insert_legacy_form_field,
    exec_insert_repeating_section_item, exec_legacy_checkbox, exec_legacy_dropdown,
    exec_legacy_text_default, exec_remove_repeating_section_item,
    exec_reorder_repeating_section_item, find_enclosing_paragraph, reject_media_or_ole_picture_op,
};

mod shape_spec;
pub use self::shape_spec::preview_image_compression;
use self::shape_spec::{
    exec_image_compress, exec_image_effects, exec_insert_shape, exec_insert_shape_inner,
    parse_opt_hex_patch, parse_opt_text_insets, parse_shape_dash_arg, parse_shape_preset_arg,
    parse_vertical_anchor_arg, read_shape_summary_json,
};

mod smartart;
use self::smartart::{
    exec_chart_inspect, exec_chart_set_axis_bounds, exec_chart_set_legend, exec_chart_set_title,
    exec_chart_set_type, exec_chart_update_series, exec_insert_smartart, exec_insert_textbox,
    exec_shape_inspect, exec_shape_link_textbox, exec_shape_set_text, exec_shape_style,
    exec_shape_unlink_textbox, exec_smartart_inspect, exec_smartart_update,
};

mod media;
use self::media::{
    build_embedded_update_spec, embedded_summary_to_json, ensure_paragraph_unprotected,
    exec_barcode_inspect, exec_barcode_update, exec_insert_barcode, exec_insert_media,
    exec_insert_ole_object, exec_media_extract, exec_media_remove, parse_opt_part_id,
    read_embedded_summary_json, read_embedded_summary_with_story, resolve_target_embedded_node_id,
};

mod decode_base64_bounded;
pub(crate) use self::decode_base64_bounded::{active_sdt_id, selection_in_table};
use self::decode_base64_bounded::{
    ancestor_sdt_id, collect_table_cell_ids, decode_base64_bounded, exec_media_inspect,
    exec_media_update, first_child_element_by_name, first_paragraph_inside,
    parse_content_control_kind, parse_drawing_position, parse_drawing_wrap_with_default_behind,
    parse_form_validation_rule_value, parse_opt_i32_list, parse_opt_sdt_lock,
    parse_optional_drawing_anchor, parse_optional_drawing_position, parse_table_borders,
    parse_toc_entries, read_image_payload, resolve_table_location, resolve_target_cell_ids,
    resolve_target_drawing_id,
};

mod bibliography;
mod zotero;
use self::zotero::register_zotero_commands;
use self::bibliography::{
    exec_bibliography_delete_source, exec_bibliography_insert_bibliography,
    exec_bibliography_insert_citation, exec_bibliography_list_sources, exec_bibliography_set_style,
    exec_bibliography_update_bibliography, exec_bibliography_upsert_source,
};

struct LoadedSubdoc {
    pkg: OoxmlPackage,
    canon_path: std::path::PathBuf,
    os_read_only: bool,
}

struct MasterTemplateSource {
    pkg: OoxmlPackage,
    resolved_path: Option<std::path::PathBuf>,
    is_dotx: bool,
}

struct SubdocApplyTarget {
    rel_id: String,
    target_path: String,
    locked: bool,
    dirty: bool,
}

fn exec_insert_caption(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "anchorParagraphId",
            "label",
            "text",
            "separator",
            "position",
            "includeChapterNumber",
            "includeChapterLevel",
            "bookmarkName",
        ],
    )?;
    ensure_selection_editable(session)?;
    let story = session.selection().story().clone();
    let anchor_paragraph_id = opt_node_id(map, "anchorParagraphId")?
        .unwrap_or(session.ordered_selection().start.paragraph_id);
    check_target_node_editable(session, &story, anchor_paragraph_id)?;

    let label = opt_str(map, "label")?.unwrap_or("Figure").to_owned();
    let text = opt_str(map, "text")?.unwrap_or("").to_owned();
    let separator = opt_str(map, "separator")?.unwrap_or(": ").to_owned();
    let position = match opt_str(map, "position")?.unwrap_or("below") {
        "above" | "Above" => CaptionPosition::Above,
        "below" | "Below" => CaptionPosition::Below,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported caption position `{other}`"
            )));
        }
    };
    let include_chapter_level = if let Some(lvl_u64) = opt_u64(map, "includeChapterLevel")? {
        let lvl = u8::try_from(lvl_u64)
            .ok()
            .filter(|v| (1..=9).contains(v))
            .ok_or_else(|| {
                CommandError::BadRequest("`includeChapterLevel` must be in 1..=9".to_owned())
            })?;
        Some(lvl)
    } else if opt_bool(map, "includeChapterNumber")?.unwrap_or(false) {
        Some(1)
    } else {
        None
    };
    let bookmark_name = opt_str(map, "bookmarkName")?.map(ToOwned::to_owned);

    let change = session.transact_story(
        story,
        [TreeDocOp::InsertCaption {
            anchor_paragraph_id,
            label,
            text,
            separator,
            position,
            include_chapter_level,
            bookmark_name,
        }],
        TransactionOptions::interactive(),
    )?;
    let caption_para_id = change.created_nodes.first().map(|id| id.0);
    Ok((true, json!({ "captionParagraphId": caption_para_id })))
}

fn caption_entries_to_tof_entries(
    captions: &[CollectedCaptionEntry],
    label: &str,
    include_label_and_number: bool,
    hyperlink: bool,
) -> Vec<TocEntry> {
    let mut out = Vec::new();
    for cap in captions {
        if !cap.label.eq_ignore_ascii_case(label) {
            continue;
        }
        let title = if include_label_and_number {
            cap.text.clone()
        } else {
            rocx_layout::strip_caption_label_and_number(&cap.text, label)
        };
        out.push(TocEntry {
            title,
            page_number: cap.page_number.clone(),
            bookmark: hyperlink.then(|| cap.bookmark.clone()).flatten(),
            level: 1,
        });
    }
    out
}

fn toc_entries_for_spec(
    toc_entries: &[CollectedTocEntry],
    spec: &rocx_layout::TocSpec,
) -> Vec<TocEntry> {
    let (min_lvl, max_lvl) = spec.outline_range.unwrap_or((1, 3));
    let mut out = Vec::new();
    for entry in toc_entries {
        let include = if let Some(ref tc_id) = entry.tc_identifier {
            spec.include_tc
                && spec
                    .tc_identifier
                    .as_deref()
                    .is_none_or(|want| want.eq_ignore_ascii_case(tc_id))
        } else {
            entry.level >= min_lvl && entry.level <= max_lvl
        };
        if !include {
            continue;
        }
        out.push(TocEntry {
            title: entry.title.clone(),
            page_number: entry.page_number.clone(),
            bookmark: entry.bookmark.clone(),
            level: entry.level,
        });
    }
    out
}

fn exec_insert_table_of_figures(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "insertAfterParagraphId",
            "label",
            "includeLabelAndNumber",
            "hyperlink",
            "entries",
        ],
    )?;
    ensure_selection_editable(session)?;
    if !matches!(session.selection().story(), StoryScope::Body) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.bodyOnlyToc"),
        )));
    }
    let insert_after_paragraph_id = if map.contains_key("insertAfterParagraphId") {
        opt_node_id(map, "insertAfterParagraphId")?
    } else {
        Some(session.ordered_selection().start.paragraph_id)
    };
    if let Some(pid) = insert_after_paragraph_id {
        check_target_node_editable(session, &StoryScope::Body, pid)?;
    }

    let label = opt_str(map, "label")?.unwrap_or("Figure").to_owned();
    let include_label_and_number = opt_bool(map, "includeLabelAndNumber")?.unwrap_or(true);
    let hyperlink = opt_bool(map, "hyperlink")?.unwrap_or(true);
    let entries = if map.get("entries").is_some() {
        parse_toc_entries(map.get("entries"))?
    } else {
        let layout = session.ensure_print_layout_arc()?;
        caption_entries_to_tof_entries(
            &layout.caption_entries,
            &label,
            include_label_and_number,
            hyperlink,
        )
    };

    let change = session.transact_story(
        StoryScope::Body,
        [TreeDocOp::InsertTableOfFigures {
            insert_after_paragraph_id,
            label,
            include_label_and_number,
            entries,
        }],
        TransactionOptions::interactive(),
    )?;
    let tof_id = change.created_nodes.iter().copied().find(|&id| {
        find_element_in_part(session.package().main_part(), id).is_some_and(|e| e.is_wml("sdt"))
    });
    Ok((true, json!({ "tofId": tof_id.map(|id| id.0) })))
}

struct XrefTargetSpec {
    bookmark: String,
    create_bm: Option<TreeDocOp>,
    instruction: String,
    placeholder: String,
}

pub const MAX_CONCORDANCE_BYTES: usize = 1_048_576;
pub const MAX_CONCORDANCE_ENTRIES: usize = 2_000;

struct ConcordanceRule {
    search_term: String,
    spec: IndexEntrySpec,
}

struct VisibleTextChunk {
    text: String,
    utf16_start: usize,
    byte_to_utf16: Vec<usize>,
}

impl VisibleTextChunk {
    fn new(utf16_start: usize) -> Self {
        Self {
            text: String::new(),
            utf16_start,
            byte_to_utf16: vec![0],
        }
    }

    fn push_str(&mut self, s: &str) {
        let mut u16_acc = *self.byte_to_utf16.last().unwrap_or(&0);
        for ch in s.chars() {
            u16_acc += ch.len_utf16();
            for _ in 0..ch.len_utf8() {
                self.byte_to_utf16.push(u16_acc);
            }
        }
        self.text.push_str(s);
    }

    fn utf16_end(&self) -> usize {
        self.utf16_start + *self.byte_to_utf16.last().unwrap_or(&0)
    }
}

struct BodyParaScan {
    chunks: Vec<VisibleTextChunk>,
    existing_xe: BTreeMap<usize, BTreeSet<(String, Option<String>)>>,
    utf16_cursor: usize,
    field_depth: usize,
    in_instr: bool,
    active_xe_start: usize,
    active_xe_instr: String,
    break_chunk: bool,
}

impl BodyParaScan {
    fn new() -> Self {
        Self {
            chunks: Vec::new(),
            existing_xe: BTreeMap::new(),
            utf16_cursor: 0,
            field_depth: 0,
            in_instr: false,
            active_xe_start: 0,
            active_xe_instr: String::new(),
            break_chunk: true,
        }
    }

    fn record_xe_instr(&mut self, offset: usize, instr: &str) {
        if let FieldKind::Xe {
            main_entry,
            sub_entry,
            ..
        } = parse_field_instruction(instr)
        {
            self.existing_xe.entry(offset).or_default().insert((
                main_entry.to_lowercase(),
                sub_entry.map(|s| s.to_lowercase()),
            ));
        }
    }

    fn push_visible_text(&mut self, s: &str) {
        if s.is_empty() {
            return;
        }
        let need_new = self.break_chunk
            || self
                .chunks
                .last()
                .is_none_or(|c| c.utf16_end() != self.utf16_cursor);
        if need_new {
            self.chunks.push(VisibleTextChunk::new(self.utf16_cursor));
        }
        if let Some(chunk) = self.chunks.last_mut() {
            chunk.push_str(s);
        }
        self.break_chunk = false;
        self.utf16_cursor += s.encode_utf16().count();
    }
}

struct PartUpdateTarget<'a> {
    pkg: &'a OoxmlPackage,
    part_id: &'a PartId,
    part: &'a OoxmlPart,
    index: &'a PartIndex,
}

fn collect_toc_sdt_ops(
    target: &PartUpdateTarget<'_>,
    layout: &DocumentLayout,
    ops: &mut Vec<TreeDocOp>,
    covered_sdts: &mut BTreeSet<NodeId>,
) {
    let mut stack = vec![&target.part.root];
    while let Some(el) = stack.pop() {
        if (el.kind == NodeKind::ContentControl || el.is_wml("sdt"))
            && let Some(instr) = extract_sdt_toc_instruction(el)
            && let Some(spec) = parse_toc_spec(&instr)
        {
            covered_sdts.insert(el.id);
            if is_toc_sdt_updatable(target.pkg, target.part_id, target.index, el.id) {
                let entries = if let Some(ref lbl) = spec.caption_label {
                    caption_entries_to_tof_entries(
                        &layout.caption_entries,
                        lbl,
                        spec.include_caption_label_and_number,
                        true,
                    )
                } else {
                    toc_entries_for_spec(&layout.toc_entries, &spec)
                };
                ops.push(TreeDocOp::ReplaceTocResult {
                    toc_id: el.id,
                    entries,
                });
            }
            continue;
        }
        for ch in el.children.iter().rev() {
            if let Some(ce) = ch.as_element() {
                stack.push(ce);
            }
        }
    }
}

struct FieldScanEnv<'a> {
    target: &'a PartUpdateTarget<'a>,
    settled_fields: &'a BTreeMap<NodeId, String>,
    index_summary: Option<&'a str>,
    bibliography: &'a BibliographyStore,
    cited_tags: &'a [String],
}

fn is_wml_dirty(el: &OoxmlElement) -> bool {
    el.wml_attr("dirty")
        .is_some_and(|v| matches!(v, "1" | "true" | "on"))
}

#[derive(Default)]
struct ParaFieldScanner {
    active_begin: Option<NodeId>,
    active_dirty: bool,
    instr_buf: String,
    cached_buf: String,
    in_instr: bool,
    in_result: bool,
    depth: usize,
}

impl ParaFieldScanner {
    fn step(&mut self, el: &OoxmlElement, env: &FieldScanEnv<'_>, ops: &mut Vec<TreeDocOp>) {
        if el.kind == NodeKind::FldSimple {
            self.handle_fld_simple(el, env, ops);
            return;
        }
        if el.kind == NodeKind::FldChar {
            self.handle_fld_char(el, env, ops);
            return;
        }
        if self.depth == 1 && self.in_instr && el.kind == NodeKind::InstrText {
            append_text_children(el, &mut self.instr_buf);
            return;
        }
        if self.depth == 1 && self.in_result && el.kind == NodeKind::Text {
            append_text_children(el, &mut self.cached_buf);
            return;
        }
        for ch in &el.children {
            if let Some(ce) = ch.as_element() {
                self.step(ce, env, ops);
            }
        }
    }

    fn handle_fld_simple(
        &self,
        el: &OoxmlElement,
        env: &FieldScanEnv<'_>,
        ops: &mut Vec<TreeDocOp>,
    ) {
        let Some(instr) = el.wml_attr("instr") else {
            return;
        };
        let current = project_final_paragraph_text_nodes(&el.children);
        let dirty = is_wml_dirty(el);
        if is_field_updatable(env.target.pkg, env.target.part_id, env.target.index, el.id)
            && let Some(next_val) = resolve_special_or_settled_field(el.id, instr, env)
            && (next_val != current || dirty)
        {
            ops.push(TreeDocOp::SetFieldResult {
                field_start_id: el.id,
                result: next_val,
            });
        }
    }

    fn handle_fld_char(
        &mut self,
        el: &OoxmlElement,
        env: &FieldScanEnv<'_>,
        ops: &mut Vec<TreeDocOp>,
    ) {
        match el.wml_attr("fldCharType") {
            Some("begin") => {
                self.depth += 1;
                if self.depth == 1 {
                    self.active_begin = Some(el.id);
                    self.active_dirty = is_wml_dirty(el);
                    self.instr_buf.clear();
                    self.cached_buf.clear();
                    self.in_instr = true;
                    self.in_result = false;
                }
            }
            Some("separate") if self.depth == 1 => {
                self.in_instr = false;
                self.in_result = true;
            }
            Some("end") => {
                if self.depth == 1
                    && let Some(begin_id) = self.active_begin.take()
                {
                    let dirty = std::mem::take(&mut self.active_dirty);
                    if is_field_updatable(
                        env.target.pkg,
                        env.target.part_id,
                        env.target.index,
                        begin_id,
                    ) && let Some(next_val) =
                        resolve_special_or_settled_field(begin_id, &self.instr_buf, env)
                        && (next_val != self.cached_buf || dirty)
                    {
                        ops.push(TreeDocOp::SetFieldResult {
                            field_start_id: begin_id,
                            result: next_val,
                        });
                    }
                }
                if self.depth <= 1 {
                    self.active_dirty = false;
                    self.in_instr = false;
                    self.in_result = false;
                }
                self.depth = self.depth.saturating_sub(1);
            }
            _ => {}
        }
    }
}

const EMU_PER_PT: f64 = 12_700.0;
const MIN_DRAWING_EMU: i64 = 9_525;
const MAX_DRAWING_EMU: i64 = 27_273_042_316_900;
const FALLBACK_SQUARE_EMU: i64 = 914_400;

const ASVG_NS_URI: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";

/// Planning configuration shared between `image.compress` execution and live UI preview.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageCompressPlanOptions {
    /// Target resolution preset (`Print220`, `Web150`, `Email96`, or `Custom`).
    pub preset: ImageCompressionPreset,
    /// Explicit PPI when `preset == Custom`.
    pub custom_ppi: Option<u16>,
    /// JPEG encoding quality (`10..=100`).
    pub jpeg_quality: u8,
    /// Optional JPEG XL encoding quality (`10..=100`; `100` encodes losslessly).
    pub jxl_quality: Option<u8>,
    /// Output container format (`Auto`, `Jpeg`, `Png`, `Jxl`).
    pub format: ImageCompressionFormat,
    /// When `true`, physically crops `<a:srcRect>` margins and resets `<a:srcRect>`.
    pub delete_cropped_areas: bool,
    /// When `true`, compresses all eligible pictures across the package atomically.
    pub apply_to_all: bool,
}

impl ImageCompressPlanOptions {
    /// Resolves effective target PPI for this preset/custom choice.
    #[must_use]
    pub const fn effective_target_ppi(self) -> Option<u16> {
        match self.preset {
            ImageCompressionPreset::Custom => self.custom_ppi,
            other => other.target_ppi(),
        }
    }

    /// Resolves effective JPEG XL quality (`10..=100`, falling back to `jpeg_quality`).
    #[must_use]
    pub const fn effective_jxl_quality(self) -> u8 {
        match self.jxl_quality {
            Some(q) => q,
            None => self.jpeg_quality,
        }
    }
}

/// Summary of planned or previewed raster compression savings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImageCompressPreview {
    /// Number of drawings that will shrink and be replaced.
    pub target_count: usize,
    /// Number of SVG drawings skipped cleanly.
    pub skipped_svg_count: usize,
    /// Number of raster drawings skipped because re-encoding did not shrink them.
    pub skipped_unshrunk_count: usize,
    /// Aggregate original byte size of shrinking target assets.
    pub original_bytes: usize,
    /// Aggregate compressed byte size of shrinking target assets.
    pub compressed_bytes: usize,
}

impl ImageCompressPreview {
    /// Total bytes saved across shrinking targets.
    #[must_use]
    pub const fn saved_bytes(self) -> usize {
        self.original_bytes.saturating_sub(self.compressed_bytes)
    }
}

struct PlannedCompressionBatch {
    targets: Vec<CompressedImageTarget>,
    preview: ImageCompressPreview,
}

struct TableLocation {
    table_id: NodeId,
    row_id: NodeId,
    cell_id: NodeId,
    row_index: usize,
    col_index: usize,
}

pub(super) fn story_scope_list_for_update_all_export(pkg: &OoxmlPackage) -> Vec<StoryScope> {
    refresh_all_fields::story_scope_list_for_update_all(pkg)
}

#[cfg(test)]
mod tests;
