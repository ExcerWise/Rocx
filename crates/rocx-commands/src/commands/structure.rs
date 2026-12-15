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
    ChartSummary, CompiledIndexParagraph, CompressedImageTarget, ContentControlKind, ContentControlListItem,
    ContentControlLock, ContentControlSummary, ContentControlValue, DocumentProtectionEdit,
    DrawingAnchorSpec, DrawingCrop, DrawingPositionSpec, DrawingWrap, DrawingWrapText,
    EmbeddedMediaSpec, EmbeddedObjectKind, EmbeddedObjectSummary, EmbeddedObjectUpdateSpec,
    EquationInput, ExpandedSubdocProjection, HeaderFooterKind, HeaderFooterType, HistoryGroup,
    HorizontalAlign, HorizontalPlacement, HorizontalRelativeFrom, IndexEntrySpec,
    LegacyFormFieldKind, LegacyFormFieldSpec, LifecycleOp,
    MAX_EMBEDDED_OBJECT_BYTES, MAX_MASTER_AGGREGATE_BYTES, MAX_MASTER_SUBDOCS, MAX_SMARTART_DEPTH,
    MasterSplitSpec, MediaPosterImage, NodeKind, NoteKind, OoxmlElement, OoxmlNode, OoxmlPackage,
    OoxmlPart, PackageKind, PageFieldKind, PartIndex, SectionBreakType, SectionPageSetupSpec,
    ShapeInsertSpec, ShapeSummary, ShapeTextInsets, ShapeUpdateSpec, ShapeVerticalAnchor,
    SmartArtNode, SmartArtNodeRole, SmartArtSpec, StoreRejection, StoryScope, TableAlignment,
    TableBorderEdge,
    TableBorderWrite, TableCellHorizontalAlignment, TableCellMarginsSpec,
    TableCellVerticalAlignment, TableFloatingPositionSpec, TableLookSpec, TableRowHeightRule,
    TableSortKey, TableSortSpec, TableWidthUnit, TargetMode, TemplateApplyOptions, TocEntry,
    TransactionOptions, TreeDocOp, TreePackageStore, VerticalAlign, VerticalPlacement,
    VerticalRelativeFrom, WatermarkSpec, XmlNamespace, apply_template_package_with_options,
    assemble_master_document, build_master_document_from_splits,
    collapse_expanded_master_package, decode_subdoc_target_to_path,
    ec_level_id_str, encode_subdoc_target_uri, extract_blocks_to_subdocument_package,
    extract_embedded_object_bytes_in_part, format_bibliography_entry, format_inline_citation,
    inline_sdt_at_utf16, inline_sdt_start_utf16, is_bibliography_sdt_updatable, is_drawing_editable,
    is_field_updatable, is_index_sdt_updatable, is_inline_unit_atom, is_paragraph_forms_protected,
    is_table_formula_updatable, is_toc_sdt_updatable, list_embedded_objects, list_master_subdocs,
    list_styles, master_doc::package_expanded_bytes, merge_subdoc_packages,
    merge_subdocs_into_master_with_spans, normalize_hex_rgb, omml_to_latex,
    ops::find_element_in_part, package_has_subdocs, paragraph_has_revision_markup,
    paragraph_touches_revision_span, parse_ec_level_str, parse_symbology_str,
    project_final_paragraph_text, read_barcode_spec, read_bibliography_from_package,
    read_chart_summary, read_document_protection, read_drawing_effects, read_embedded_object_summary,
    read_section_hf_state, read_shape_summary, read_smartart_spec, read_tracking_settings,
    section_anchor_paragraph, serialize_ooxml_element, sort_bibliography_sources, symbology_id_str,
    validate_subdoc_target_path,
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
    register_master_commands(entries);
}

fn register_master_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "master.listSubDocuments",
        false,
        false,
        can_always_hf_state,
        exec_master_list_subdocuments,
    );
    register_cmd(
        entries,
        "master.insertSubDocument",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_insert_subdocument,
    );
    register_cmd(
        entries,
        "master.removeSubDocument",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_remove_subdocument,
    );
    register_cmd(
        entries,
        "master.reorderSubDocuments",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_reorder_subdocuments,
    );
    register_cmd(
        entries,
        "master.unlinkSubDocument",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_unlink_subdocument,
    );
    register_cmd(
        entries,
        "master.compileBook",
        true,
        true,
        can_always_hf_state,
        exec_master_compile_book,
    );
    register_cmd(
        entries,
        "master.expandSubDocuments",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_expand_subdocuments,
    );
    register_cmd(
        entries,
        "master.collapseSubDocuments",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_collapse_subdocuments,
    );
    register_cmd(
        entries,
        "master.setSubDocumentLock",
        false,
        false,
        can_set_master_subdoc_lock,
        exec_master_set_subdocument_lock,
    );
    register_cmd(
        entries,
        "master.createSubDocument",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_create_subdocument,
    );
    register_cmd(
        entries,
        "master.mergeSubDocuments",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_merge_subdocuments,
    );
    register_cmd(
        entries,
        "master.splitSubDocument",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_master_split_subdocument,
    );
    register_cmd(
        entries,
        "master.convertToMaster",
        false,
        false,
        can_master_convert_to_master,
        exec_master_convert_to_master,
    );
    register_cmd(
        entries,
        "master.applyTemplateToAll",
        true,
        true,
        can_master_apply_template_to_all,
        exec_master_apply_template_to_all,
    );
}

fn can_set_master_subdoc_lock(session: &EditorSession) -> super::CanExecuteState {
    if session.is_viewing_mode() || super::is_read_only_protected(session.package()) {
        return localized_disabled(session, "disabledReason.viewing");
    }
    enabled_state(false)
}

fn check_master_writable(pkg: &OoxmlPackage) -> Result<(), CommandError> {
    if read_tracking_settings(pkg).track_revisions {
        return Err(CommandError::Rejected(
            StoreRejection::TrackedChangesUnsupported,
        ));
    }
    let prot = read_document_protection(pkg);
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::None => {}
            DocumentProtectionEdit::TrackedChanges => {
                return Err(CommandError::Rejected(
                    StoreRejection::TrackedChangesUnsupported,
                ));
            }
            DocumentProtectionEdit::ReadOnly
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::Forms => {
                return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
            }
        }
    }
    Ok(())
}

fn ensure_docx_extension(path: &std::path::Path, label: &str) -> Result<(), CommandError> {
    let ok = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("docx"));
    if !ok {
        return Err(CommandError::SandboxViolation(format!(
            "{label} must have a `.docx` extension: `{}`",
            path.display()
        )));
    }
    Ok(())
}

fn serialize_subdoc_entries(session: &EditorSession) -> Vec<Value> {
    if session.is_master_expanded() {
        return session
            .master_expansion_state()
            .entries
            .iter()
            .enumerate()
            .map(|(order, entry)| {
                let block_ids: Vec<u64> = entry.owned_block_ids.iter().map(|id| id.0).collect();
                json!({
                    "relId": entry.rel_id,
                    "targetPath": entry.target_path,
                    "nodeId": entry.owned_block_ids.first().map_or(0, |id| id.0),
                    "order": order,
                    "locked": entry.locked,
                    "osReadOnly": entry.os_read_only,
                    "dirty": entry.dirty,
                    "blockIds": block_ids,
                })
            })
            .collect();
    }
    list_master_subdocs(session.package())
        .into_iter()
        .map(|entry| {
            let os_ro = resolve_subdoc_candidate_path(session, &entry.target_path)
                .ok()
                .and_then(|p| std::fs::metadata(&p).ok())
                .is_some_and(|m| m.permissions().readonly());
            json!({
                "relId": entry.rel_id,
                "targetPath": entry.target_path,
                "nodeId": entry.node_id.0,
                "order": entry.order,
                "locked": session.subdoc_lock_state(&entry.rel_id),
                "osReadOnly": os_ro,
                "dirty": false,
            })
        })
        .collect()
}

fn canonicalize_subdoc_dir(
    session: &EditorSession,
    dir: &std::path::Path,
) -> Result<std::path::PathBuf, CommandError> {
    let checked = session.sandbox().resolve_read_dir(dir)?;
    std::fs::canonicalize(&checked).map_err(|_| {
        CommandError::SandboxViolation(format!(
            "master document parent directory failed canonicalization: `{}`",
            dir.display()
        ))
    })
}

fn join_decoded_relative_components(
    mut base: std::path::PathBuf,
    decoded: &std::path::Path,
    raw_label: &str,
) -> Result<std::path::PathBuf, CommandError> {
    for comp in decoded.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if !base.pop() {
                    return Err(CommandError::SandboxViolation(format!(
                        "subdocument relative path escapes root: `{raw_label}`"
                    )));
                }
            }
            std::path::Component::Normal(seg) => base.push(seg),
            std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                return Err(CommandError::SandboxViolation(format!(
                    "subdocument relative path contains forbidden prefix or root: `{raw_label}`"
                )));
            }
        }
    }
    Ok(base)
}

fn master_parent_dir(session: &EditorSession, label: &str) -> Result<std::path::PathBuf, CommandError> {
    let master_path = session.lifecycle().source_path.as_deref().ok_or_else(|| {
        CommandError::SandboxViolation(format!(
            "cannot resolve relative subdocument `{label}` without a saved master document path"
        ))
    })?;
    let parent = master_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            CommandError::SandboxViolation(
                "master document has no valid parent directory".to_owned(),
            )
        })?;
    canonicalize_subdoc_dir(session, parent)
}

fn resolve_subdoc_candidate_path(
    session: &EditorSession,
    raw_target: &str,
) -> Result<std::path::PathBuf, CommandError> {
    let trimmed = raw_target.trim();
    let decoded = decode_subdoc_target_to_path(trimmed)?;
    ensure_docx_extension(&decoded, "subdocument target")?;

    let candidate = if decoded.is_absolute() {
        decoded
    } else {
        if !trimmed
            .get(..5)
            .is_some_and(|p| p.eq_ignore_ascii_case("file:"))
            && (trimmed.contains("//") || trimmed.contains("\\\\"))
        {
            return Err(CommandError::SandboxViolation(format!(
                "subdocument relative path contains empty segments: `{trimmed}`"
            )));
        }
        let canon_parent = master_parent_dir(session, trimmed)?;
        join_decoded_relative_components(canon_parent, &decoded, trimmed)?
    };

    let resolved = session.sandbox().resolve_read_path(&candidate)?;
    crate::sandbox::ensure_safe_read_leaf(&candidate)?;
    let canon = std::fs::canonicalize(&resolved).map_err(|err| {
        CommandError::Io(rocx_io::IoError::InvalidInput(format!(
            "unable to canonicalize `{}`: {err}",
            resolved.display()
        )))
    })?;
    ensure_docx_extension(&canon, "resolved subdocument")?;
    Ok(canon)
}

fn check_subdoc_insert_target_sandbox(
    session: &EditorSession,
    raw_target: &str,
) -> Result<(), CommandError> {
    let trimmed = raw_target.trim();
    let decoded = decode_subdoc_target_to_path(trimmed)?;
    ensure_docx_extension(&decoded, "subdocument target")?;
    if !session.sandbox().is_confined() {
        return Ok(());
    }
    let has_parent_dir = decoded
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir));
    if !has_parent_dir {
        return Ok(());
    }
    if session.lifecycle().source_path.is_some() {
        let canon_parent = master_parent_dir(session, trimmed)?;
        let candidate = join_decoded_relative_components(canon_parent, &decoded, trimmed)?;
        if !session
            .sandbox()
            .read_roots()
            .iter()
            .any(|r| candidate.starts_with(r) && candidate != *r)
        {
            return Err(CommandError::SandboxViolation(format!(
                "subdocument relative path `{trimmed}` escapes confined read roots"
            )));
        }
        return Ok(());
    }
    Err(CommandError::SandboxViolation(format!(
        "subdocument relative traversal `{trimmed}` rejected without a bound master path"
    )))
}

fn verify_no_nested_subdoc_cycle(
    session: &EditorSession,
    sub_pkg: &OoxmlPackage,
    parent_target: &str,
    ancestors: &BTreeSet<std::path::PathBuf>,
) -> Result<(), CommandError> {
    for nested in list_master_subdocs(sub_pkg) {
        if let Ok(nested_canon) = resolve_subdoc_candidate_path(session, &nested.target_path)
            && ancestors.contains(&nested_canon)
        {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                format!(
                    "cyclic subdocument reference detected via `{parent_target}` -> `{}`",
                    nested.target_path
                ),
            )));
        }
    }
    Err(CommandError::Rejected(StoreRejection::InvalidOperation(
        format!("nested subdocument recursion (depth > 1) is forbidden in `{parent_target}`"),
    )))
}

fn map_subdoc_inflate_err(
    err: rocx_store::StoreError,
    remaining: usize,
    limits: &rocx_contracts::ResourceLimits,
) -> CommandError {
    if let rocx_store::StoreError::Contract(EngineError::ResourceLimitExceeded(ref msg)) = err
        && ((remaining < limits.max_package_bytes && msg.contains("max_package_bytes"))
            || (remaining < limits.max_part_bytes && msg.contains("max_part_bytes")))
    {
        return CommandError::PayloadTooLarge(format!(
            "master document aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes: {msg}"
        ));
    }
    err.into()
}

struct LoadedSubdoc {
    pkg: OoxmlPackage,
    canon_path: std::path::PathBuf,
    os_read_only: bool,
}

fn load_one_subdoc_with_meta(
    session: &EditorSession,
    target_path: &str,
    ancestors: &mut BTreeSet<std::path::PathBuf>,
    total_expanded: &mut usize,
) -> Result<LoadedSubdoc, CommandError> {
    let canon = resolve_subdoc_candidate_path(session, target_path)?;
    if ancestors.contains(&canon) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            format!("cyclic subdocument reference detected: `{target_path}`"),
        )));
    }
    let os_read_only = std::fs::metadata(&canon)
        .map(|m| m.permissions().readonly())
        .unwrap_or(false);
    let limits = *session.resource_limits();
    let remaining = MAX_MASTER_AGGREGATE_BYTES.saturating_sub(*total_expanded);
    let max_zip = limits.max_package_bytes.min(remaining);
    let bytes = read_bounded_file(&canon, max_zip).map_err(|err| {
        if remaining < limits.max_package_bytes
            && let CommandError::Engine(EngineError::ResourceLimitExceeded(msg)) = err
        {
            CommandError::PayloadTooLarge(format!(
                "master document aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes: {msg}"
            ))
        } else {
            err
        }
    })?;
    let narrowed_limits = rocx_contracts::ResourceLimits {
        max_package_bytes: limits.max_package_bytes.min(remaining),
        max_part_bytes: limits.max_part_bytes.min(remaining),
        ..limits
    };
    let (sub_pkg, _) = OoxmlPackage::from_bytes(&bytes, &narrowed_limits)
        .map_err(|err| map_subdoc_inflate_err(err, remaining, &limits))?;
    if sub_pkg.package_kind() != PackageKind::Document {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            format!("subdocument `{target_path}` is not a Word document package"),
        )));
    }
    let expanded = package_expanded_bytes(&sub_pkg)?;
    *total_expanded = total_expanded.saturating_add(expanded);
    if *total_expanded > MAX_MASTER_AGGREGATE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes"
        )));
    }
    ancestors.insert(canon.clone());
    if package_has_subdocs(&sub_pkg) {
        let err = verify_no_nested_subdoc_cycle(session, &sub_pkg, target_path, ancestors);
        ancestors.remove(&canon);
        return err.map(|()| LoadedSubdoc {
            pkg: sub_pkg,
            canon_path: canon,
            os_read_only,
        });
    }
    ancestors.remove(&canon);
    Ok(LoadedSubdoc {
        pkg: sub_pkg,
        canon_path: canon,
        os_read_only,
    })
}

fn load_one_subdoc_checked(
    session: &EditorSession,
    target_path: &str,
    ancestors: &mut BTreeSet<std::path::PathBuf>,
    total_expanded: &mut usize,
) -> Result<OoxmlPackage, CommandError> {
    load_one_subdoc_with_meta(session, target_path, ancestors, total_expanded).map(|l| l.pkg)
}

fn init_master_ancestors(session: &EditorSession) -> BTreeSet<std::path::PathBuf> {
    let mut ancestors = BTreeSet::new();
    if let Some(master_path) = session.lifecycle().source_path.as_deref()
        && let Ok(canon) = std::fs::canonicalize(master_path)
    {
        ancestors.insert(canon);
    }
    ancestors
}

fn exec_master_list_subdocuments(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        false,
        json!({
            "expanded": session.is_master_expanded(),
            "subDocuments": subdocs,
            "count": subdocs.len(),
        }),
    ))
}

fn active_body_block_from_selection(session: &EditorSession) -> Option<NodeId> {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return None;
    }
    let body = super::outline::find_body_element(session.package())?;
    let movable_len = super::outline::body_movable_len(body);
    let ordered = session.ordered_selection();
    let idx = super::outline::find_body_child_index(body, movable_len, ordered.start.paragraph_id)?;
    body.children.get(idx).and_then(OoxmlNode::as_element).map(|e| e.id)
}

fn exec_master_insert_subdocument(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["targetPath", "insertAfterBlockId", "atSelection"])?;
    check_master_writable(session.package())?;
    if session.is_master_expanded() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "cannot insert a subdocument link while subdocuments are expanded; collapse subdocuments first"
                .to_owned(),
        )));
    }
    let target_path = req_str(map, "targetPath")?.trim().to_owned();
    validate_subdoc_target_path(&target_path)?;
    check_subdoc_insert_target_sandbox(session, &target_path)?;
    let at_selection = opt_bool(map, "atSelection")?.unwrap_or(false);
    let insert_after_block_id = match opt_node_id(map, "insertAfterBlockId")? {
        Some(id) => Some(id),
        None if at_selection => active_body_block_from_selection(session),
        None => None,
    };
    let before_rels: BTreeSet<String> = list_master_subdocs(session.package())
        .into_iter()
        .map(|e| e.rel_id)
        .collect();
    session.apply_lifecycle_op(
        &LifecycleOp::InsertSubDocument {
            insert_after_block_id,
            target_path: target_path.clone(),
        },
        TransactionOptions::interactive(),
    )?;
    let entries = list_master_subdocs(session.package());
    let created = entries
        .iter()
        .find(|e| !before_rels.contains(&e.rel_id))
        .or_else(|| entries.last());
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "relId": created.map(|e| e.rel_id.clone()),
            "targetPath": target_path,
            "nodeId": created.map(|e| e.node_id.0),
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

fn exec_master_remove_subdocument(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["relId"])?;
    check_master_writable(session.package())?;
    if session.is_master_expanded() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "cannot remove a subdocument link while subdocuments are expanded; collapse subdocuments first"
                .to_owned(),
        )));
    }
    let rel_id = req_str(map, "relId")?.trim().to_owned();
    session.apply_lifecycle_op(
        &LifecycleOp::RemoveSubDocument {
            rel_id: rel_id.clone(),
        },
        TransactionOptions::interactive(),
    )?;
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "removedRelId": rel_id,
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

fn exec_master_reorder_subdocuments(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["relIds"])?;
    check_master_writable(session.package())?;
    if session.is_master_expanded() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "cannot reorder subdocument links while subdocuments are expanded; collapse subdocuments first"
                .to_owned(),
        )));
    }
    let raw_ids = map.get("relIds").and_then(Value::as_array).ok_or_else(|| {
        CommandError::BadRequest("`relIds` must be an array of strings".to_owned())
    })?;
    let mut rel_ids = Vec::with_capacity(raw_ids.len());
    for item in raw_ids {
        let Some(s) = item.as_str() else {
            return Err(CommandError::BadRequest(
                "`relIds` elements must be strings".to_owned(),
            ));
        };
        rel_ids.push(s.trim().to_owned());
    }
    let change = session.apply_lifecycle_op(
        &LifecycleOp::ReorderSubDocuments { rel_ids },
        TransactionOptions::interactive(),
    )?;
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        change.from_revision != change.to_revision,
        json!({
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

fn exec_master_unlink_subdocument(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["relId", "insertSectionBreak"])?;
    check_master_writable(session.package())?;
    if session.is_master_expanded() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "cannot unlink a subdocument while subdocuments are expanded; collapse subdocuments first"
                .to_owned(),
        )));
    }
    let rel_id = req_str(map, "relId")?.trim().to_owned();
    let insert_section_break = opt_bool(map, "insertSectionBreak")?.unwrap_or(true);
    let entry = list_master_subdocs(session.package())
        .into_iter()
        .find(|e| e.rel_id == rel_id)
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                "subdocument relationship `{rel_id}` not found"
            )))
        })?;
    let mut ancestors = init_master_ancestors(session);
    let mut total_expanded = package_expanded_bytes(session.package())?;
    let sub_pkg = load_one_subdoc_checked(
        session,
        &entry.target_path,
        &mut ancestors,
        &mut total_expanded,
    )?;
    session.apply_lifecycle_op(
        &LifecycleOp::ReplaceSubDocumentWithBlocks {
            rel_id: rel_id.clone(),
            subdoc_package: Box::new(sub_pkg),
            insert_section_break,
        },
        TransactionOptions::interactive(),
    )?;
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "unlinkedRelId": rel_id,
            "targetPath": entry.target_path,
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

fn unlock_compiled_export_session(tmp: &mut EditorSession) -> Result<(), CommandError> {
    let prot = read_document_protection(tmp.package());
    if prot.enforced || prot.edit != DocumentProtectionEdit::None {
        tmp.apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::None,
                enforced: false,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )?;
    }
    if read_tracking_settings(tmp.package()).track_revisions {
        tmp.transact_story(
            StoryScope::Body,
            vec![TreeDocOp::SetTrackRevisions { enabled: false }],
            TransactionOptions::interactive(),
        )?;
    }
    Ok(())
}

fn exec_master_compile_book(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    if !super::is_non_mutating_master_export("master.compileBook", Some(params)) {
        check_master_writable(session.package())?;
    }
    reject_unknown_keys(map, &["outputPath", "insertChapterSectionBreaks"])?;
    let output_path = opt_str(map, "outputPath")?.map(str::trim);
    let insert_breaks = opt_bool(map, "insertChapterSectionBreaks")?.unwrap_or(true);

    if let Some(raw_out) = output_path {
        if raw_out.is_empty() {
            return Err(CommandError::BadRequest(
                "`outputPath` must not be empty".to_owned(),
            ));
        }
        let resolved_out = resolve_write_str(session, raw_out)?;
        ensure_docx_extension(std::path::Path::new(raw_out), "outputPath")?;
        ensure_docx_extension(&resolved_out, "outputPath")?;
    }

    if session.is_master_expanded() {
        let Some(raw_out) = output_path else {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "master document is already expanded; collapse subdocuments or pass `outputPath` to export"
                    .to_owned(),
            )));
        };
        let chapter_count = session.master_expansion_state().entries.len();
        let mut tmp = EditorSession::from_package(
            session.package().clone(),
            None,
            session.clone_ephemeral_config(),
        )?;
        unlock_compiled_export_session(&mut tmp)?;
        let _ = refresh_all_fields_in_session(&mut tmp)?;
        let layout = tmp.ensure_print_layout_arc()?;
        let page_count = layout.pages.len();
        let bytes = tmp.package().to_bytes()?;
        let written_path =
            write_document_bytes(session.sandbox(), std::path::Path::new(raw_out), &bytes)?;
        return Ok((
            false,
            json!({
                "chapterCount": chapter_count,
                "pageCount": page_count,
                "outputPath": written_path.to_string_lossy(),
                "replacedActiveDocument": false,
            }),
        ));
    }

    let entries = list_master_subdocs(session.package());
    if entries.len() > MAX_MASTER_SUBDOCS {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document subdocument count {} exceeds {MAX_MASTER_SUBDOCS}",
            entries.len()
        )));
    }
    let mut ancestors = init_master_ancestors(session);
    let mut total_expanded = package_expanded_bytes(session.package())?;
    if total_expanded > MAX_MASTER_AGGREGATE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes"
        )));
    }

    let mut loaded: Vec<(String, OoxmlPackage)> = Vec::with_capacity(entries.len());
    for entry in &entries {
        let pkg = load_one_subdoc_checked(
            session,
            &entry.target_path,
            &mut ancestors,
            &mut total_expanded,
        )?;
        loaded.push((entry.rel_id.clone(), pkg));
    }
    let refs: Vec<(&str, &OoxmlPackage)> = loaded
        .iter()
        .map(|(rid, pkg)| (rid.as_str(), pkg))
        .collect();
    let compiled = assemble_master_document(session.package(), &refs, insert_breaks)?;
    let mut tmp = EditorSession::from_package(compiled, None, session.clone_ephemeral_config())?;
    if output_path.is_some() {
        unlock_compiled_export_session(&mut tmp)?;
    }
    let _ = refresh_all_fields_in_session(&mut tmp)?;
    let layout = tmp.ensure_print_layout_arc()?;
    let page_count = layout.pages.len();

    if let Some(raw_out) = output_path {
        let bytes = tmp.package().to_bytes()?;
        let written_path =
            write_document_bytes(session.sandbox(), std::path::Path::new(raw_out), &bytes)?;
        return Ok((
            false,
            json!({
                "chapterCount": loaded.len(),
                "pageCount": page_count,
                "outputPath": written_path.to_string_lossy(),
                "replacedActiveDocument": false,
            }),
        ));
    }

    let refreshed_pkg = tmp.package().clone();
    session.replace_package_in_tx(refreshed_pkg, TransactionOptions::interactive())?;
    let _ = session.ensure_print_layout_arc()?;
    Ok((
        true,
        json!({
            "chapterCount": loaded.len(),
            "pageCount": page_count,
            "replacedActiveDocument": true,
        }),
    ))
}

fn exec_master_expand_subdocuments(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["insertChapterSectionBreaks"])?;
    let insert_breaks = opt_bool(map, "insertChapterSectionBreaks")?.unwrap_or(true);
    if session.is_master_expanded() {
        let subdocs = serialize_subdoc_entries(session);
        return Ok((
            false,
            json!({
                "expanded": true,
                "chapterCount": subdocs.len(),
                "count": subdocs.len(),
                "subDocuments": subdocs,
            }),
        ));
    }
    check_master_writable(session.package())?;
    let entries = list_master_subdocs(session.package());
    if entries.is_empty() {
        return Ok((
            false,
            json!({
                "expanded": false,
                "chapterCount": 0,
                "count": 0,
                "subDocuments": [],
            }),
        ));
    }
    if entries.len() > MAX_MASTER_SUBDOCS {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document subdocument count {} exceeds {MAX_MASTER_SUBDOCS}",
            entries.len()
        )));
    }
    let mut ancestors = init_master_ancestors(session);
    let mut total_expanded = package_expanded_bytes(session.package())?;
    if total_expanded > MAX_MASTER_AGGREGATE_BYTES {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document aggregate payload exceeds {MAX_MASTER_AGGREGATE_BYTES} bytes"
        )));
    }
    let mut loaded: Vec<LoadedSubdoc> = Vec::with_capacity(entries.len());
    for entry in &entries {
        loaded.push(load_one_subdoc_with_meta(
            session,
            &entry.target_path,
            &mut ancestors,
            &mut total_expanded,
        )?);
    }
    let refs: Vec<(&str, &OoxmlPackage)> = entries
        .iter()
        .zip(loaded.iter())
        .map(|(e, l)| (e.rel_id.as_str(), &l.pkg))
        .collect();
    let (expanded_pkg, spans) =
        merge_subdocs_into_master_with_spans(session.package(), &refs, insert_breaks)?;

    let mut tmp = EditorSession::from_package(expanded_pkg, None, session.clone_ephemeral_config())?;
    let _ = refresh_all_fields_in_session(&mut tmp)?;
    let refreshed_pkg = tmp.package().clone();

    let prev_collapsed_locks = session.master_expansion_state().collapsed_locks.clone();
    let mut state_entries = Vec::with_capacity(entries.len());
    for (span, item) in spans.into_iter().zip(loaded.into_iter()) {
        let prot = read_document_protection(&item.pkg);
        let subdoc_protected = prot.enforced && prot.edit != DocumentProtectionEdit::None;
        let locked = prev_collapsed_locks
            .get(&span.rel_id)
            .copied()
            .unwrap_or(item.os_read_only || subdoc_protected);
        state_entries.push(crate::session::ExpandedSubdocState {
            rel_id: span.rel_id,
            target_path: span.target_path,
            resolved_path: item.canon_path,
            locked,
            os_read_only: item.os_read_only,
            dirty: false,
            original_package: item.pkg,
            owned_block_ids: span.block_ids,
            leading_break_id: span.leading_break_id,
            trailing_break_id: span.trailing_break_id,
        });
    }
    let next_state = crate::session::MasterExpansionState {
        expanded: true,
        entries: state_entries,
        collapsed_locks: prev_collapsed_locks,
    };
    session.replace_package_with_master_state(
        refreshed_pkg,
        next_state,
        TransactionOptions::interactive(),
    )?;
    session.invalidate_layout();
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "expanded": true,
            "chapterCount": subdocs.len(),
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

fn exec_master_collapse_subdocuments(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["saveChanges", "discardChanges"])?;
    let save_changes = opt_bool(map, "saveChanges")?.unwrap_or(true);
    let discard_changes = opt_bool(map, "discardChanges")?.unwrap_or(false);
    if !session.is_master_expanded() {
        let subdocs = serialize_subdoc_entries(session);
        return Ok((
            false,
            json!({
                "expanded": false,
                "savedCount": 0,
                "count": subdocs.len(),
                "subDocuments": subdocs,
            }),
        ));
    }
    check_master_writable(session.package())?;
    let state = session.master_expansion_state().clone();
    let mut prepared_saves: Vec<(std::path::PathBuf, Vec<u8>)> = Vec::new();
    for entry in &state.entries {
        if entry.dirty && !entry.locked {
            if save_changes {
                let _ = session.sandbox().resolve_write_path(&entry.resolved_path)?;
                let extracted = extract_blocks_to_subdocument_package(
                    session.package(),
                    &entry.owned_block_ids,
                    None,
                    Some(&entry.original_package),
                )?;
                let bytes = extracted.to_bytes()?;
                prepared_saves.push((entry.resolved_path.clone(), bytes));
            } else if !discard_changes {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "one or more expanded subdocuments have unsaved changes".to_owned(),
                )));
            }
        }
    }

    let projections = state.projections();
    let collapsed_pkg = collapse_expanded_master_package(session.package(), &projections)?;

    let saved_count = prepared_saves.len();
    for (target_path, bytes) in prepared_saves {
        crate::sandbox::write_atomic_bytes(session.sandbox(), &target_path, &bytes)?;
    }

    let mut next_collapsed_locks = state.collapsed_locks;
    for entry in &state.entries {
        next_collapsed_locks.insert(entry.rel_id.clone(), entry.locked);
    }
    let next_state = crate::session::MasterExpansionState {
        expanded: false,
        entries: Vec::new(),
        collapsed_locks: next_collapsed_locks,
    };
    session.replace_package_with_master_state(
        collapsed_pkg,
        next_state,
        TransactionOptions::interactive(),
    )?;
    session.invalidate_layout();
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "expanded": false,
            "savedCount": saved_count,
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

fn exec_master_set_subdocument_lock(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["relId", "locked", "syncFileReadOnly"])?;
    if session.is_viewing_mode() || super::is_read_only_protected(session.package()) {
        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
    }
    let rel_id = req_str(map, "relId")?.trim().to_owned();
    let locked = opt_bool(map, "locked")?.ok_or_else(|| {
        CommandError::BadRequest("missing required boolean `locked`".to_owned())
    })?;
    let sync_ro = opt_bool(map, "syncFileReadOnly")?.unwrap_or(false);

    let (resolved_path_opt, mut os_ro) = if session.is_master_expanded() {
        let entry = session
            .master_expansion_state()
            .entries
            .iter()
            .find(|e| e.rel_id == rel_id)
            .ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                    "subdocument relationship `{rel_id}` not found"
                )))
            })?;
        (Some(entry.resolved_path.clone()), entry.os_read_only)
    } else {
        let entry = list_master_subdocs(session.package())
            .into_iter()
            .find(|e| e.rel_id == rel_id)
            .ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                    "subdocument relationship `{rel_id}` not found"
                )))
            })?;
        let path_opt = if sync_ro {
            Some(resolve_subdoc_candidate_path(session, &entry.target_path)?)
        } else {
            resolve_subdoc_candidate_path(session, &entry.target_path).ok()
        };
        let ro = path_opt
            .as_deref()
            .and_then(|p| std::fs::metadata(p).ok())
            .is_some_and(|m| m.permissions().readonly());
        (path_opt, ro)
    };

    if sync_ro {
        let fs_path = resolved_path_opt.ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                "cannot resolve filesystem path for `{rel_id}`"
            )))
        })?;
        let write_path = session.sandbox().resolve_write_path(&fs_path)?;
        let meta = std::fs::metadata(&write_path).map_err(|err| {
            CommandError::Io(rocx_io::IoError::InvalidInput(format!(
                "unable to inspect permissions for `{}`: {err}",
                write_path.display()
            )))
        })?;
        let mut perms = meta.permissions();
        perms.set_readonly(locked);
        std::fs::set_permissions(&write_path, perms).map_err(|err| {
            CommandError::Io(rocx_io::IoError::InvalidInput(format!(
                "unable to set read-only permission on `{}`: {err}",
                write_path.display()
            )))
        })?;
        os_ro = locked;
    }

    session.set_subdoc_lock_state(&rel_id, locked, sync_ro.then_some(os_ro));
    session.invalidate_layout();
    Ok((
        false,
        json!({
            "relId": rel_id,
            "locked": locked,
            "osReadOnly": os_ro,
        }),
    ))
}

pub(crate) fn is_reserved_dos_stem(stem: &str) -> bool {
    if stem.eq_ignore_ascii_case("CON")
        || stem.eq_ignore_ascii_case("PRN")
        || stem.eq_ignore_ascii_case("AUX")
        || stem.eq_ignore_ascii_case("NUL")
    {
        return true;
    }
    let bytes = stem.as_bytes();
    if bytes.len() == 4 && matches!(bytes[3], b'1'..=b'9') {
        let prefix = &stem[..3];
        return prefix.eq_ignore_ascii_case("COM") || prefix.eq_ignore_ascii_case("LPT");
    }
    false
}

pub(crate) fn sanitize_subdoc_filename_stem(heading_text: &str) -> String {
    let mut out = String::new();
    let mut prev_sep = false;
    for ch in heading_text.trim().chars() {
        if ch.is_alphanumeric() {
            out.push(ch);
            prev_sep = false;
        } else if (ch == ' ' || ch == '-' || ch == '_') && !out.is_empty() && !prev_sep {
            out.push(if ch == ' ' { '_' } else { ch });
            prev_sep = true;
        }
        if out.chars().count() >= 48 {
            break;
        }
    }
    let trimmed = out.trim_matches(['_', '-', '.', ' ']).to_owned();
    if trimmed.is_empty() || is_reserved_dos_stem(&trimmed) {
        "Subdocument".to_owned()
    } else {
        trimmed
    }
}

fn derive_non_colliding_subdoc_path(
    dir: &std::path::Path,
    heading_text: &str,
) -> std::path::PathBuf {
    let stem = sanitize_subdoc_filename_stem(heading_text);
    if stem == "Subdocument" {
        for idx in 1..=10_000 {
            let candidate = dir.join(format!("{stem}_{idx}.docx"));
            if !candidate.exists() {
                return candidate;
            }
        }
    }
    let first = dir.join(format!("{stem}.docx"));
    if !first.exists() {
        return first;
    }
    for idx in 2..=10_000 {
        let candidate = dir.join(format!("{stem}_{idx}.docx"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}_{}.docx", std::process::id()))
}

fn resolve_subdoc_write_target_and_uri(
    session: &EditorSession,
    output_path_opt: Option<&str>,
    fallback_dir: Option<&std::path::Path>,
    heading_hint: &str,
) -> Result<(std::path::PathBuf, String), CommandError> {
    let master_dir = session
        .lifecycle()
        .source_path
        .as_deref()
        .and_then(|p| p.parent())
        .filter(|p| !p.as_os_str().is_empty());

    let (write_candidate, raw_rel_opt) = if let Some(raw_out) = output_path_opt {
        let trimmed = raw_out.trim();
        if trimmed.is_empty() {
            return Err(CommandError::BadRequest(
                "`outputPath` must not be empty".to_owned(),
            ));
        }
        let decoded = decode_subdoc_target_to_path(trimmed)?;
        ensure_docx_extension(&decoded, "outputPath")?;
        if decoded.is_absolute() {
            (decoded, None)
        } else if let Some(base_dir) = master_dir.or(fallback_dir) {
            let canon_base = session
                .sandbox()
                .resolve_write_path(&base_dir.join(".__subdoc_probe__.docx"))
                .ok()
                .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
                .unwrap_or_else(|| base_dir.to_path_buf());
            let joined = join_decoded_relative_components(canon_base, &decoded, trimmed)?;
            (joined, Some(decoded))
        } else {
            (decoded, None)
        }
    } else {
        let base_dir = master_dir.or(fallback_dir).ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "master document must be saved before creating a subdocument without `outputPath`"
                    .to_owned(),
            ))
        })?;
        let candidate = derive_non_colliding_subdoc_path(base_dir, heading_hint);
        (candidate, None)
    };

    let verified_write = session.sandbox().resolve_write_path(&write_candidate)?;
    ensure_docx_extension(&verified_write, "outputPath")?;
    let target_uri = if let Some(mp_dir) = master_dir
        && let Ok(canon_mp_dir) = std::fs::canonicalize(mp_dir)
        && let Some(parent) = verified_write.parent()
        && let Some(fname) = verified_write.file_name()
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
        && let Ok(rel_dir) = canon_parent.strip_prefix(&canon_mp_dir)
    {
        let rel = if rel_dir.as_os_str().is_empty() {
            std::path::PathBuf::from(fname)
        } else {
            rel_dir.join(fname)
        };
        encode_subdoc_target_uri(&rel.to_string_lossy())
    } else if let Some(rel) = raw_rel_opt {
        encode_subdoc_target_uri(&rel.to_string_lossy())
    } else {
        encode_subdoc_target_uri(&verified_write.to_string_lossy())
    };
    Ok((verified_write, target_uri))
}

fn allocate_fresh_subdoc_rel_id(session: &EditorSession) -> String {
    let pkg = session.package();
    let main_id = pkg.main_part_id();
    let existing: BTreeSet<&str> = pkg
        .relationships()
        .for_owner(Some(main_id))
        .iter()
        .map(|r| r.id.as_str())
        .chain(
            session
                .master_expansion_state()
                .entries
                .iter()
                .map(|e| e.rel_id.as_str()),
        )
        .collect();
    let mut seq = 1usize;
    loop {
        let cand = format!("rId{seq}");
        if !existing.contains(cand.as_str()) {
            return cand;
        }
        seq += 1;
    }
}

fn block_first_heading_text(body: &OoxmlElement, start_idx: usize, end_idx: usize) -> String {
    for child in &body.children[start_idx..end_idx] {
        if let Some(elem) = child.as_element()
            && elem.kind == NodeKind::Paragraph
        {
            let text = project_final_paragraph_text(elem);
            if !text.trim().is_empty() {
                return text;
            }
        }
    }
    String::new()
}

fn insert_boundary_break_in_cloned_pkg(
    pkg: &OoxmlPackage,
    insert_at_body_idx: usize,
) -> Result<(OoxmlPackage, NodeId), CommandError> {
    let mut tmp = TreePackageStore::new(pkg.clone());
    let body = super::outline::find_body_element(tmp.package()).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "document body missing".to_owned(),
        ))
    })?;
    let body_id = body.id;
    let movable_len = super::outline::body_movable_len(body);
    let any_para = body
        .children[..movable_len]
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::Paragraph)
        .map(|e| {
            let len16 = project_final_paragraph_text(e).encode_utf16().count();
            (e.id, len16)
        })
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "cannot insert subdocument boundary break without a paragraph".to_owned(),
            ))
        })?;
    let anchor_idx = body.children[..movable_len]
        .iter()
        .position(|n| n.id() == any_para.0)
        .unwrap_or(0);
    let split_change = tmp.transact_story(
        StoryScope::Body,
        [TreeDocOp::SplitParagraph {
            paragraph_id: any_para.0,
            offset: any_para.1,
            tail_style_id: None,
        }],
        TransactionOptions::with_history(false),
    )?;
    let break_id = split_change
        .created_nodes
        .iter()
        .copied()
        .find(|&id| {
            tmp.body()
                .index()
                .location(id)
                .is_some_and(|loc| loc.parent == Some(body_id))
        })
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "failed to create section break paragraph".to_owned(),
            ))
        })?;
    let cur_idx = anchor_idx + 1;
    let clamped_pre = insert_at_body_idx.min(movable_len);
    let target_post_split = if clamped_pre <= anchor_idx {
        clamped_pre
    } else {
        clamped_pre + 1
    };
    let mut ops = vec![TreeDocOp::SetSectionMark {
        paragraph_id: break_id,
        break_type: Some(SectionBreakType::NextPage),
    }];
    if cur_idx != target_post_split {
        ops.push(TreeDocOp::MoveBodyBlockRange {
            start_index: cur_idx,
            end_index: cur_idx + 1,
            target_index: target_post_split,
        });
    }
    tmp.transact_story(StoryScope::Body, ops, TransactionOptions::with_history(false))?;
    Ok((tmp.package().clone(), break_id))
}

fn exec_master_create_subdocument(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["startBlockId", "endBlockId", "outputPath"])?;
    check_master_writable(session.package())?;
    let current_subdoc_count = if session.is_master_expanded() {
        session.master_expansion_state().entries.len()
    } else {
        list_master_subdocs(session.package()).len()
    };
    if current_subdoc_count >= MAX_MASTER_SUBDOCS {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document chapter count cannot exceed {MAX_MASTER_SUBDOCS}"
        )));
    }

    let start_param = opt_node_id(map, "startBlockId")?;
    let end_param = opt_node_id(map, "endBlockId")?;
    let output_param = opt_str(map, "outputPath")?;

    let (start_idx, end_idx, block_ids, heading_hint, trailing_sect) = {
        let pkg = session.package();
        let body = super::outline::find_body_element(pkg).ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "document body missing".to_owned(),
            ))
        })?;
        let movable_len = super::outline::body_movable_len(body);
        if movable_len == 0 {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "document has no body blocks to extract".to_owned(),
            )));
        }
        let cascade = super::formatting::build_cascade(session);
        let fallbacks = super::outline::build_style_heading_fallbacks(pkg);
        let (s_idx, e_idx) = match (start_param, end_param) {
            (Some(sid), Some(eid)) => {
                let s = super::outline::find_body_child_index(body, movable_len, sid)
                    .ok_or(StoreRejection::NodeNotFound)?;
                let e = super::outline::find_body_child_index(body, movable_len, eid)
                    .ok_or(StoreRejection::NodeNotFound)?;
                if s > e {
                    return Err(CommandError::BadRequest(
                        "`startBlockId` must precede or equal `endBlockId`".to_owned(),
                    ));
                }
                (s, e + 1)
            }
            (Some(sid), None) => {
                let s = super::outline::find_body_child_index(body, movable_len, sid)
                    .ok_or(StoreRejection::NodeNotFound)?;
                super::outline::compute_outline_subtree_range(body, s, &cascade, &fallbacks)
                    .ok_or(StoreRejection::NodeNotFound)?
            }
            (None, Some(_)) => {
                return Err(CommandError::BadRequest(
                    "`endBlockId` requires `startBlockId`".to_owned(),
                ));
            }
            (None, None) => {
                if !matches!(session.selection().story(), StoryScope::Body) {
                    return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                        "selection must be in document body to create a subdocument".to_owned(),
                    )));
                }
                let ordered = session.ordered_selection();
                let s = super::outline::find_body_child_index(
                    body,
                    movable_len,
                    ordered.start.paragraph_id,
                )
                .ok_or(StoreRejection::NodeNotFound)?;
                let e = super::outline::find_body_child_index(
                    body,
                    movable_len,
                    ordered.end.paragraph_id,
                )
                .ok_or(StoreRejection::NodeNotFound)?;
                if s != e {
                    let (lo, hi) = if s <= e { (s, e) } else { (e, s) };
                    (lo, hi + 1)
                } else {
                    super::outline::compute_outline_subtree_range(body, s, &cascade, &fallbacks)
                        .ok_or(StoreRejection::NodeNotFound)?
                }
            }
        };

        let existing_subdoc_nodes: BTreeSet<NodeId> = list_master_subdocs(pkg)
            .into_iter()
            .map(|e| e.node_id)
            .collect();
        let mut collected_ids = Vec::with_capacity(e_idx - s_idx);
        for child in &body.children[s_idx..e_idx] {
            let Some(ce) = child.as_element() else {
                continue;
            };
            if existing_subdoc_nodes.contains(&ce.id) || ce.kind == NodeKind::SubDoc {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "cannot create a subdocument from existing subdocument links".to_owned(),
                )));
            }
            if session.is_master_expanded()
                && (session.owning_subdoc_for_node(ce.id).is_some()
                    || session.is_subdoc_boundary_break_node(ce.id))
            {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "cannot create a subdocument from blocks already belonging to a subdocument"
                        .to_owned(),
                )));
            }
            collected_ids.push(ce.id);
        }
        if collected_ids.is_empty() {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "selected range contains no blocks to extract".to_owned(),
            )));
        }
        let hint = block_first_heading_text(body, s_idx, e_idx);
        let sect = body
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
            .cloned();
        (s_idx, e_idx, collected_ids, hint, sect)
    };

    let (write_path, target_uri) =
        resolve_subdoc_write_target_and_uri(session, output_param, None, &heading_hint)?;
    let sub_pkg = extract_blocks_to_subdocument_package(
        session.package(),
        &block_ids,
        trailing_sect.as_deref(),
        None,
    )?;
    let sub_bytes = sub_pkg.to_bytes()?;
    let written_path =
        crate::sandbox::write_atomic_bytes(session.sandbox(), &write_path, &sub_bytes)?;
    let canon_written = std::fs::canonicalize(&written_path).unwrap_or(written_path);
    let fresh_rel_id = allocate_fresh_subdoc_rel_id(session);

    if session.is_master_expanded() {
        let insert_break_idx = if start_idx > 0 { start_idx } else { end_idx };
        let (next_pkg, break_id) =
            insert_boundary_break_in_cloned_pkg(session.package(), insert_break_idx)?;
        let (leading_break_id, trailing_break_id) = if start_idx > 0 {
            (Some(break_id), None)
        } else {
            (None, Some(break_id))
        };

        let body_after = super::outline::find_body_element(&next_pkg).ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "document body missing".to_owned(),
            ))
        })?;
        let block_order: BTreeMap<NodeId, usize> = body_after
            .children
            .iter()
            .enumerate()
            .filter_map(|(i, n)| n.as_element().map(|e| (e.id, i)))
            .collect();
        let new_first_pos = block_order.get(&block_ids[0]).copied().unwrap_or(0);

        let mut next_state = session.master_expansion_state().clone();
        let insert_entry_idx = next_state
            .entries
            .iter()
            .position(|e| {
                e.owned_block_ids
                    .first()
                    .and_then(|id| block_order.get(id))
                    .is_some_and(|&pos| pos > new_first_pos)
            })
            .unwrap_or(next_state.entries.len());

        next_state.entries.insert(
            insert_entry_idx,
            crate::session::ExpandedSubdocState {
                rel_id: fresh_rel_id.clone(),
                target_path: target_uri.clone(),
                resolved_path: canon_written,
                locked: false,
                os_read_only: false,
                dirty: false,
                original_package: sub_pkg,
                owned_block_ids: block_ids.clone(),
                leading_break_id,
                trailing_break_id,
            },
        );
        session.replace_package_with_master_state(
            next_pkg,
            next_state,
            TransactionOptions::interactive(),
        )?;
        session.invalidate_layout();
        let subdocs = serialize_subdoc_entries(session);
        return Ok((
            true,
            json!({
                "relId": fresh_rel_id,
                "targetPath": target_uri,
                "resolvedPath": session
                    .master_expansion_state()
                    .entries[insert_entry_idx]
                    .resolved_path
                    .to_string_lossy(),
                "blockIds": block_ids.iter().map(|id| id.0).collect::<Vec<_>>(),
                "count": subdocs.len(),
                "subDocuments": subdocs,
            }),
        ));
    }

    let proj = ExpandedSubdocProjection {
        rel_id: fresh_rel_id,
        target_path: target_uri.clone(),
        block_ids,
        leading_break_id: None,
        trailing_break_id: None,
    };
    let next_pkg = collapse_expanded_master_package(session.package(), &[proj])?;
    let next_state = session.master_expansion_state().clone();
    session.replace_package_with_master_state(
        next_pkg,
        next_state,
        TransactionOptions::interactive(),
    )?;
    session.invalidate_layout();
    let created_rel = list_master_subdocs(session.package())
        .into_iter()
        .find(|e| e.target_path == target_uri)
        .map(|e| e.rel_id);
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "relId": created_rel,
            "targetPath": target_uri,
            "resolvedPath": canon_written.to_string_lossy(),
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

fn parse_rel_id_list(map: &serde_json::Map<String, Value>) -> Result<Vec<String>, CommandError> {
    let raw_ids = map.get("relIds").and_then(Value::as_array).ok_or_else(|| {
        CommandError::BadRequest("`relIds` must be an array of strings".to_owned())
    })?;
    if raw_ids.len() < 2 {
        return Err(CommandError::BadRequest(
            "`relIds` must contain at least 2 contiguous subdocument IDs".to_owned(),
        ));
    }
    let mut out = Vec::with_capacity(raw_ids.len());
    let mut seen = BTreeSet::new();
    for item in raw_ids {
        let Some(s) = item.as_str() else {
            return Err(CommandError::BadRequest(
                "`relIds` elements must be strings".to_owned(),
            ));
        };
        let trimmed = s.trim();
        if trimmed.is_empty() || !seen.insert(trimmed.to_owned()) {
            return Err(CommandError::BadRequest(
                "`relIds` must contain unique non-empty relationship IDs".to_owned(),
            ));
        }
        out.push(trimmed.to_owned());
    }
    Ok(out)
}

fn exec_master_merge_subdocuments(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["relIds"])?;
    check_master_writable(session.package())?;
    let rel_ids = parse_rel_id_list(map)?;

    if session.is_master_expanded() {
        let state = session.master_expansion_state().clone();
        let mut indices = Vec::with_capacity(rel_ids.len());
        for rid in &rel_ids {
            let pos = state
                .entries
                .iter()
                .position(|e| &e.rel_id == rid)
                .ok_or_else(|| {
                    CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                        "subdocument relationship `{rid}` not found"
                    )))
                })?;
            indices.push(pos);
        }
        for pair in indices.windows(2) {
            if pair[0] + 1 != pair[1] {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "merged subdocuments must be contiguous in document order".to_owned(),
                )));
            }
        }
        let first_idx = indices[0];
        let last_idx = *indices.last().expect("len >= 2");
        for &idx in &indices {
            let entry = &state.entries[idx];
            if entry.locked || entry.os_read_only {
                return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
            }
            let _ = session.sandbox().resolve_write_path(&entry.resolved_path)?;
        }

        let mut extracted_pkgs = Vec::with_capacity(indices.len());
        for &idx in &indices {
            let entry = &state.entries[idx];
            if entry.dirty {
                extracted_pkgs.push(extract_blocks_to_subdocument_package(
                    session.package(),
                    &entry.owned_block_ids,
                    None,
                    Some(&entry.original_package),
                )?);
            } else {
                extracted_pkgs.push(entry.original_package.clone());
            }
        }
        let other_refs: Vec<&OoxmlPackage> = extracted_pkgs[1..].iter().collect();
        let merged_pkg = merge_subdoc_packages(&extracted_pkgs[0], &other_refs, true)?;
        let merged_bytes = merged_pkg.to_bytes()?;
        let base_path = state.entries[first_idx].resolved_path.clone();
        let _ = crate::sandbox::write_atomic_bytes(session.sandbox(), &base_path, &merged_bytes)?;

        // Remove interior boundary breaks between the merged entries, or insert one if none existed
        // so TreePackageStore records a package change aligned with MasterExpansionState undo.
        let mut interior_breaks = Vec::new();
        for (offset, &idx) in indices.iter().enumerate() {
            let e = &state.entries[idx];
            if offset > 0
                && let Some(lid) = e.leading_break_id
            {
                interior_breaks.push(lid);
            }
            if offset + 1 < indices.len()
                && let Some(tid) = e.trailing_break_id
            {
                interior_breaks.push(tid);
            }
        }
        let mut next_pkg = session.package().clone();
        if !interior_breaks.is_empty() {
            let break_set: BTreeSet<NodeId> = interior_breaks.iter().copied().collect();
            let mut main_part = next_pkg.main_part().clone();
            let body_elem = super::outline::find_body_element(&next_pkg).ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(
                    "document body missing".to_owned(),
                ))
            })?;
            let filtered_children: Vec<OoxmlNode> = body_elem
                .children
                .iter()
                .filter(|n| !n.as_element().is_some_and(|e| break_set.contains(&e.id)))
                .cloned()
                .collect();
            let updated_body = body_elem.with_children(filtered_children);
            let updated_root_children: Vec<OoxmlNode> = main_part
                .root
                .children
                .iter()
                .map(|n| {
                    if n.as_element().is_some_and(|e| e.id == body_elem.id) {
                        OoxmlNode::Element(updated_body.clone())
                    } else {
                        n.clone()
                    }
                })
                .collect();
            main_part.root = main_part.root.with_children(updated_root_children);
            rocx_store::ensure_part(&mut next_pkg, main_part)?;
            rocx_store::validate_package_invariants(&next_pkg)?;
        } else {
            let split_target = state.entries[first_idx]
                .owned_block_ids
                .last()
                .copied()
                .ok_or_else(|| {
                    CommandError::Rejected(StoreRejection::InvalidOperation(
                        "merged base subdocument has no blocks".to_owned(),
                    ))
                })?;
            let body = super::outline::find_body_element(&next_pkg).ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(
                    "document body missing".to_owned(),
                ))
            })?;
            let movable_len = super::outline::body_movable_len(body);
            let pos = super::outline::find_body_child_index(body, movable_len, split_target)
                .unwrap_or(0);
            let (pkg_with_brk, brk_id) =
                insert_boundary_break_in_cloned_pkg(&next_pkg, pos + 1)?;
            let mut next_state = state;
            next_state.entries[first_idx].owned_block_ids.push(brk_id);
            for &idx in &indices[1..] {
                let absorbed = next_state.entries[idx].owned_block_ids.clone();
                next_state.entries[first_idx].owned_block_ids.extend(absorbed);
            }
            next_state.entries[first_idx].trailing_break_id =
                next_state.entries[last_idx].trailing_break_id;
            next_state.entries[first_idx].original_package = merged_pkg;
            next_state.entries[first_idx].dirty = false;
            for &idx in indices[1..].iter().rev() {
                let removed = next_state.entries.remove(idx);
                next_state.collapsed_locks.remove(&removed.rel_id);
            }
            session.replace_package_with_master_state(
                pkg_with_brk,
                next_state,
                TransactionOptions::interactive(),
            )?;
            session.invalidate_layout();
            let subdocs = serialize_subdoc_entries(session);
            return Ok((
                true,
                json!({
                    "mergedIntoRelId": rel_ids[0],
                    "removedRelIds": &rel_ids[1..],
                    "count": subdocs.len(),
                    "subDocuments": subdocs,
                }),
            ));
        }

        let mut next_state = state;
        for &idx in &indices[1..] {
            let absorbed = next_state.entries[idx].owned_block_ids.clone();
            next_state.entries[first_idx].owned_block_ids.extend(absorbed);
        }
        next_state.entries[first_idx].trailing_break_id =
            next_state.entries[last_idx].trailing_break_id;
        next_state.entries[first_idx].original_package = merged_pkg;
        next_state.entries[first_idx].dirty = false;
        for &idx in indices[1..].iter().rev() {
            let removed = next_state.entries.remove(idx);
            next_state.collapsed_locks.remove(&removed.rel_id);
        }
        session.replace_package_with_master_state(
            next_pkg,
            next_state,
            TransactionOptions::interactive(),
        )?;
        session.invalidate_layout();
        let subdocs = serialize_subdoc_entries(session);
        return Ok((
            true,
            json!({
                "mergedIntoRelId": rel_ids[0],
                "removedRelIds": &rel_ids[1..],
                "count": subdocs.len(),
                "subDocuments": subdocs,
            }),
        ));
    }

    let existing = list_master_subdocs(session.package());
    let mut indices = Vec::with_capacity(rel_ids.len());
    for rid in &rel_ids {
        let pos = existing
            .iter()
            .position(|e| &e.rel_id == rid)
            .ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                    "subdocument relationship `{rid}` not found"
                )))
            })?;
        indices.push(pos);
    }
    for pair in indices.windows(2) {
        if pair[0] + 1 != pair[1] {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "merged subdocuments must be contiguous in document order".to_owned(),
            )));
        }
    }
    for rid in &rel_ids {
        if session.subdoc_lock_state(rid) {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }
    }

    let mut ancestors = init_master_ancestors(session);
    let mut total_expanded = package_expanded_bytes(session.package())?;
    let mut loaded = Vec::with_capacity(indices.len());
    for &idx in &indices {
        let item = load_one_subdoc_with_meta(
            session,
            &existing[idx].target_path,
            &mut ancestors,
            &mut total_expanded,
        )?;
        if item.os_read_only {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }
        let _ = session.sandbox().resolve_write_path(&item.canon_path)?;
        loaded.push(item);
    }
    let other_refs: Vec<&OoxmlPackage> = loaded[1..].iter().map(|l| &l.pkg).collect();
    let merged_pkg = merge_subdoc_packages(&loaded[0].pkg, &other_refs, true)?;
    let merged_bytes = merged_pkg.to_bytes()?;
    let _ = crate::sandbox::write_atomic_bytes(
        session.sandbox(),
        &loaded[0].canon_path,
        &merged_bytes,
    )?;

    let sel_before = Some(session.final_selection_mark());
    session.with_atomic_package_undo(StoryScope::Body, sel_before, |store| {
        for rid in &rel_ids[1..] {
            store.apply_lifecycle_op(
                &LifecycleOp::RemoveSubDocument {
                    rel_id: rid.clone(),
                },
                TransactionOptions::with_history(false),
            )?;
        }
        Ok(((), sel_before))
    })?;
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "mergedIntoRelId": rel_ids[0],
            "removedRelIds": &rel_ids[1..],
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

fn exec_master_split_subdocument(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["relId", "splitBeforeNodeId", "outputPath"])?;
    check_master_writable(session.package())?;
    if !session.is_master_expanded() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "expand subdocuments before splitting a subdocument".to_owned(),
        )));
    }
    if session.master_expansion_state().entries.len() >= MAX_MASTER_SUBDOCS {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document chapter count cannot exceed {MAX_MASTER_SUBDOCS}"
        )));
    }

    let rel_param = opt_str(map, "relId")?.map(str::trim);
    let split_param = opt_node_id(map, "splitBeforeNodeId")?;
    let output_param = opt_str(map, "outputPath")?;

    let target_node = match split_param {
        Some(id) => id,
        None => active_body_block_from_selection(session).ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "selection must be inside an expanded subdocument to split".to_owned(),
            ))
        })?,
    };

    let body = super::outline::find_body_element(session.package()).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "document body missing".to_owned(),
        ))
    })?;
    let movable_len = super::outline::body_movable_len(body);
    let body_block_idx = super::outline::find_body_child_index(body, movable_len, target_node)
        .ok_or(StoreRejection::NodeNotFound)?;
    let split_block_id = body.children[body_block_idx]
        .as_element()
        .map(|e| e.id)
        .ok_or(StoreRejection::NodeNotFound)?;

    let state = session.master_expansion_state().clone();
    let entry_idx = session
        .owning_subdoc_index_for_node(split_block_id)
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "split target block does not belong to an expanded subdocument".to_owned(),
            ))
        })?;
    let (top_ids, bottom_ids, entry_resolved_path, entry_original_package, heading_hint) = {
        let entry = &state.entries[entry_idx];
        if let Some(expected_rel) = rel_param
            && entry.rel_id != expected_rel
        {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                format!(
                    "split target block belongs to `{}` rather than `{expected_rel}`",
                    entry.rel_id
                ),
            )));
        }
        if entry.locked || entry.os_read_only {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }

        let split_pos = entry
            .owned_block_ids
            .iter()
            .position(|&id| id == split_block_id)
            .ok_or(StoreRejection::NodeNotFound)?;
        if split_pos == 0 {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "splitBeforeNodeId must be an interior block of the subdocument (not the first block)"
                    .to_owned(),
            )));
        }

        (
            entry.owned_block_ids[..split_pos].to_vec(),
            entry.owned_block_ids[split_pos..].to_vec(),
            entry.resolved_path.clone(),
            entry.original_package.clone(),
            block_first_heading_text(body, body_block_idx, body_block_idx + 1),
        )
    };
    let fallback_dir = entry_resolved_path.parent();
    let (second_write_path, second_target_uri) =
        resolve_subdoc_write_target_and_uri(session, output_param, fallback_dir, &heading_hint)?;

    let _ = session.sandbox().resolve_write_path(&entry_resolved_path)?;
    let _ = session.sandbox().resolve_write_path(&second_write_path)?;

    let top_pkg = extract_blocks_to_subdocument_package(
        session.package(),
        &top_ids,
        None,
        Some(&entry_original_package),
    )?;
    let bottom_pkg = extract_blocks_to_subdocument_package(
        session.package(),
        &bottom_ids,
        None,
        Some(&entry_original_package),
    )?;
    let top_bytes = top_pkg.to_bytes()?;
    let bottom_bytes = bottom_pkg.to_bytes()?;

    let _ =
        crate::sandbox::write_atomic_bytes(session.sandbox(), &entry_resolved_path, &top_bytes)?;
    let second_written =
        crate::sandbox::write_atomic_bytes(session.sandbox(), &second_write_path, &bottom_bytes)?;
    let second_canon = std::fs::canonicalize(&second_written).unwrap_or(second_written);

    let (next_pkg, break_id) =
        insert_boundary_break_in_cloned_pkg(session.package(), body_block_idx)?;
    let new_rel_id = allocate_fresh_subdoc_rel_id(session);

    let mut next_state = state;
    let old_trailing = next_state.entries[entry_idx].trailing_break_id;
    next_state.entries[entry_idx].owned_block_ids = top_ids;
    next_state.entries[entry_idx].trailing_break_id = Some(break_id);
    next_state.entries[entry_idx].original_package = top_pkg;
    next_state.entries[entry_idx].dirty = false;

    next_state.entries.insert(
        entry_idx + 1,
        crate::session::ExpandedSubdocState {
            rel_id: new_rel_id.clone(),
            target_path: second_target_uri.clone(),
            resolved_path: second_canon.clone(),
            locked: false,
            os_read_only: false,
            dirty: false,
            original_package: bottom_pkg,
            owned_block_ids: bottom_ids,
            leading_break_id: None,
            trailing_break_id: old_trailing,
        },
    );

    session.replace_package_with_master_state(
        next_pkg,
        next_state,
        TransactionOptions::interactive(),
    )?;
    session.invalidate_layout();
    let subdocs = serialize_subdoc_entries(session);
    Ok((
        true,
        json!({
            "firstRelId": session.master_expansion_state().entries[entry_idx].rel_id,
            "newRelId": new_rel_id,
            "targetPath": second_target_uri,
            "resolvedPath": second_canon.to_string_lossy(),
            "count": subdocs.len(),
            "subDocuments": subdocs,
        }),
    ))
}

fn can_master_convert_to_master(session: &EditorSession) -> super::CanExecuteState {
    if package_has_subdocs(session.package()) || session.is_master_expanded() {
        return localized_disabled(session, "disabledReason.alreadyMasterDocument");
    }
    let has_movable_blocks = super::outline::find_body_element(session.package()).is_some_and(|body| {
        let len = super::outline::body_movable_len(body);
        body.children[..len]
            .iter()
            .any(|node| node.as_element().is_some())
    });
    if !has_movable_blocks {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    enabled_state(false)
}

fn parse_master_folder_layout(
    raw: Option<&str>,
) -> Result<super::master_convert::MasterFolderLayout, CommandError> {
    use super::master_convert::MasterFolderLayout;
    match raw.map(str::trim) {
        None | Some("sameFolder") => Ok(MasterFolderLayout::SameFolder),
        Some("allInSubfolder") => Ok(MasterFolderLayout::AllInSubfolder),
        Some("subdocsInSubfolder") => Ok(MasterFolderLayout::SubdocsInSubfolder),
        Some(other) => Err(CommandError::BadRequest(format!(
            "invalid `folderLayout` value `{other}`"
        ))),
    }
}

fn parse_split_start_blocks(
    map: &serde_json::Map<String, Value>,
    movable_len: usize,
) -> Result<Vec<usize>, CommandError> {
    let raw = map
        .get("splitStartBlocks")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            CommandError::BadRequest("missing required array `splitStartBlocks`".to_owned())
        })?;
    if raw.is_empty() {
        return Err(CommandError::BadRequest(
            "`splitStartBlocks` must contain at least one split block index".to_owned(),
        ));
    }
    if raw.len() > MAX_MASTER_SUBDOCS {
        return Err(CommandError::PayloadTooLarge(format!(
            "master document chapter count cannot exceed {MAX_MASTER_SUBDOCS}"
        )));
    }
    let mut out = Vec::with_capacity(raw.len());
    for (i, item) in raw.iter().enumerate() {
        let n = item.as_u64().ok_or_else(|| {
            CommandError::BadRequest("`splitStartBlocks` items must be non-negative integers".to_owned())
        })?;
        let idx = usize::try_from(n).map_err(|_| {
            CommandError::BadRequest("`splitStartBlocks` item exceeds usize".to_owned())
        })?;
        if idx >= movable_len {
            return Err(CommandError::BadRequest(format!(
                "splitStartBlocks[{i}] ({idx}) is out of range for {movable_len} body blocks"
            )));
        }
        if let Some(&prev) = out.last()
            && idx <= prev
        {
            return Err(CommandError::BadRequest(format!(
                "`splitStartBlocks` must be strictly increasing (index {i}: {idx} <= {prev})"
            )));
        }
        out.push(idx);
    }
    Ok(out)
}

fn parse_opt_subdoc_filenames(
    map: &serde_json::Map<String, Value>,
    expected_len: usize,
) -> Result<Option<Vec<String>>, CommandError> {
    match map.get("subdocFilenames") {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(arr)) => {
            if arr.len() != expected_len {
                return Err(CommandError::BadRequest(format!(
                    "`subdocFilenames` length ({}) must match `splitStartBlocks` length ({expected_len})",
                    arr.len()
                )));
            }
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item.as_str().ok_or_else(|| {
                    CommandError::BadRequest("`subdocFilenames` items must be strings".to_owned())
                })?;
                out.push(s.to_owned());
            }
            Ok(Some(out))
        }
        Some(_) => Err(CommandError::BadRequest(
            "`subdocFilenames` must be an array of strings or null".to_owned(),
        )),
    }
}

fn ensure_dir_not_symlink(dir: &std::path::Path, label: &str) -> Result<(), CommandError> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(CommandError::SandboxViolation(format!(
                    "{label} `{}` cannot be a symlink",
                    dir.display()
                )));
            }
            if !meta.is_dir() {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    format!("{label} `{}` is not a directory", dir.display()),
                )));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(CommandError::Io(rocx_io::IoError::InvalidInput(format!(
            "unable to inspect {label} `{}`: {err}",
            dir.display()
        )))),
    }
}

fn normalized_existing_or_joined(path: &std::path::Path) -> std::path::PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    if let Some(parent) = path.parent()
        && let Some(name) = path.file_name()
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        return canon_parent.join(name);
    }
    path.to_path_buf()
}

fn paths_refer_to_same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    if a == b {
        return true;
    }
    let na = normalized_existing_or_joined(a);
    let nb = normalized_existing_or_joined(b);
    if na == nb {
        return true;
    }
    #[cfg(windows)]
    {
        na.to_string_lossy()
            .eq_ignore_ascii_case(&nb.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn validate_output_file_target(
    session: &EditorSession,
    path: &std::path::Path,
    overwrite_existing: bool,
) -> Result<(), CommandError> {
    let _ = session.sandbox().resolve_write_path(path)?;
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(CommandError::SandboxViolation(format!(
                    "write target `{}` cannot be a symlink",
                    path.display()
                )));
            }
            if meta.is_dir() {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    format!("write target `{}` is a directory", path.display()),
                )));
            }
            if !overwrite_existing {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    format!("output file already exists: `{}`", path.display()),
                )));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(CommandError::Io(rocx_io::IoError::InvalidInput(format!(
            "unable to inspect `{}`: {err}",
            path.display()
        )))),
    }
}

fn exec_master_convert_to_master(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "targetDir",
            "folderLayout",
            "subfolderName",
            "masterFilename",
            "prefix",
            "splitStartBlocks",
            "keepPreambleInMaster",
            "overwriteExisting",
            "subdocFilenames",
        ],
    )?;

    if package_has_subdocs(session.package()) || session.is_master_expanded() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "document is already a master document".to_owned(),
        )));
    }

    let raw_target_dir = req_str(map, "targetDir")?.trim();
    if raw_target_dir.is_empty() {
        return Err(CommandError::BadRequest(
            "`targetDir` must not be empty".to_owned(),
        ));
    }
    let raw_target_path = std::path::Path::new(raw_target_dir);
    ensure_dir_not_symlink(raw_target_path, "targetDir")?;
    let probe_path = raw_target_path.join(".__master_convert_probe__.docx");
    let resolved_probe = session.sandbox().resolve_write_path(&probe_path)?;
    let safe_target_dir = resolved_probe
        .parent()
        .ok_or_else(|| CommandError::BadRequest("invalid `targetDir`".to_owned()))?
        .to_path_buf();

    let folder_layout = parse_master_folder_layout(opt_str(map, "folderLayout")?)?;
    let subfolder_name = opt_str(map, "subfolderName")?.unwrap_or("");
    let master_filename = req_str(map, "masterFilename")?;
    let prefix = opt_str(map, "prefix")?.unwrap_or("");
    let keep_preamble = opt_bool(map, "keepPreambleInMaster")?.unwrap_or(true);
    let overwrite_existing = opt_bool(map, "overwriteExisting")?.unwrap_or(false);

    let movable_len = {
        let body = super::outline::find_body_element(session.package()).ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "document body missing".to_owned(),
            ))
        })?;
        let raw_len = super::outline::body_movable_len(body);
        body.children[..raw_len]
            .iter()
            .filter_map(OoxmlNode::as_element)
            .count()
    };
    if movable_len == 0 {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "document has no body blocks to split".to_owned(),
        )));
    }

    let split_starts = parse_split_start_blocks(map, movable_len)?;
    let subdoc_filenames = parse_opt_subdoc_filenames(map, split_starts.len())?;
    let segment_headings =
        super::master_convert::extract_segment_headings_for_blocks(session.package(), &split_starts);
    let planned = super::master_convert::derive_master_conversion_paths_with_overrides(
        &safe_target_dir,
        folder_layout,
        subfolder_name,
        prefix,
        master_filename,
        &segment_headings,
        subdoc_filenames.as_deref(),
    )?;

    if let Some(source_path) = session.lifecycle().source_path.as_deref() {
        let collides = std::iter::once(planned.master_path.as_path())
            .chain(planned.subdocs.iter().map(|s| s.full_path.as_path()))
            .any(|candidate| paths_refer_to_same_file(source_path, candidate));
        if collides {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "conversion output path cannot overwrite the active source document".to_owned(),
            )));
        }
    }

    ensure_dir_not_symlink(&planned.master_dir, "masterDir")?;
    ensure_dir_not_symlink(&planned.subdoc_dir, "subdocDir")?;
    validate_output_file_target(session, &planned.master_path, overwrite_existing)?;
    for sub in &planned.subdocs {
        validate_output_file_target(session, &sub.full_path, overwrite_existing)?;
    }

    for dir in [&planned.master_dir, &planned.subdoc_dir] {
        std::fs::create_dir_all(dir).map_err(|err| {
            CommandError::Io(rocx_io::IoError::InvalidInput(format!(
                "unable to create directory `{}`: {err}",
                dir.display()
            )))
        })?;
        ensure_dir_not_symlink(dir, "output directory")?;
    }

    let specs: Vec<MasterSplitSpec> = split_starts
        .iter()
        .enumerate()
        .map(|(i, &start_block_idx)| MasterSplitSpec {
            start_block_idx,
            end_block_idx: split_starts.get(i + 1).copied().unwrap_or(movable_len),
            target_uri: planned.subdocs[i].relative_uri.clone(),
        })
        .collect();

    let bundle = build_master_document_from_splits(session.package(), &specs, keep_preamble)?;

    let mut written_subdoc_paths = Vec::with_capacity(bundle.subdocuments.len());
    for (sub_doc, planned_sub) in bundle.subdocuments.iter().zip(&planned.subdocs) {
        let sub_bytes = sub_doc.package.to_bytes()?;
        let written =
            crate::sandbox::write_atomic_bytes(session.sandbox(), &planned_sub.full_path, &sub_bytes)?;
        written_subdoc_paths.push(written.to_string_lossy().into_owned());
    }
    let master_bytes = bundle.master_package.to_bytes()?;
    let written_master = crate::sandbox::write_atomic_bytes(
        session.sandbox(),
        &planned.master_path,
        &master_bytes,
    )?;

    Ok((
        false,
        json!({
            "masterPath": written_master.to_string_lossy(),
            "subdocPaths": written_subdoc_paths,
            "subdocCount": bundle.subdocuments.len(),
            "preambleBlocks": bundle.preamble_block_count,
        }),
    ))
}

fn can_master_apply_template_to_all(session: &EditorSession) -> super::CanExecuteState {
    if session.is_viewing_mode() {
        return localized_disabled(session, "disabledReason.viewing");
    }
    if let Err(err) = check_master_writable(session.package()) {
        let key = match err {
            CommandError::Rejected(StoreRejection::TrackedChangesUnsupported) => {
                "disabledReason.trackedOnly"
            }
            _ => "disabledReason.viewing",
        };
        return localized_disabled(session, key);
    }
    if !session.is_master_expanded() && list_master_subdocs(session.package()).is_empty() {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    enabled_state(false)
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

fn load_master_template_source(
    session: &EditorSession,
    raw_template_path: Option<&str>,
) -> Result<MasterTemplateSource, CommandError> {
    let Some(raw) = raw_template_path else {
        return Ok(MasterTemplateSource {
            pkg: session.package().clone(),
            resolved_path: None,
            is_dotx: false,
        });
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(CommandError::BadRequest(
            "`templatePath` must not be empty".to_owned(),
        ));
    }
    let path = resolve_read_str(session, trimmed)?;
    let bytes = read_bounded_file(&path, session.resource_limits().max_package_bytes)?;
    let registry = session.format_registry_arc();
    let ext = path.extension().and_then(|s| s.to_str());
    let fmt = registry.detect_format(&bytes, ext, None).ok_or_else(|| {
        CommandError::BadRequest(format!(
            "unable to recognize template format for `{}`",
            path.display()
        ))
    })?;
    if !matches!(
        fmt,
        FormatId::Dotx | FormatId::Docx | FormatId::Dotm | FormatId::Docm
    ) {
        return Err(CommandError::BadRequest(format!(
            "template `{}` must be a .dotx, .dotm, .docx, or .docm OOXML package (got `{}`)",
            path.display(),
            fmt.as_str()
        )));
    }
    let import_opts = ImportOptions {
        limits: *session.resource_limits(),
        source_path: Some(path.clone()),
        template_open_mode: TemplateOpenMode::EditTemplate,
        ..ImportOptions::default()
    };
    let sandboxed = session.import_via_sandbox_or_custom(
        &fmt,
        &bytes,
        &import_opts,
        &rocx_sandbox::SandboxPolicy::standard(),
    )?;
    let is_dotx = matches!(fmt, FormatId::Dotx | FormatId::Dotm)
        && sandboxed.import.package.package_kind().is_template();
    Ok(MasterTemplateSource {
        pkg: sandboxed.import.package,
        resolved_path: Some(path),
        is_dotx,
    })
}

fn collect_subdoc_apply_targets(session: &EditorSession) -> Vec<SubdocApplyTarget> {
    if session.is_master_expanded() {
        return session
            .master_expansion_state()
            .entries
            .iter()
            .map(|e| SubdocApplyTarget {
                rel_id: e.rel_id.clone(),
                target_path: e.target_path.clone(),
                locked: e.locked,
                dirty: e.dirty,
            })
            .collect();
    }
    list_master_subdocs(session.package())
        .into_iter()
        .map(|e| SubdocApplyTarget {
            rel_id: e.rel_id,
            target_path: e.target_path,
            locked: false,
            dirty: false,
        })
        .collect()
}

fn style_id_set(pkg: &OoxmlPackage) -> BTreeSet<String> {
    list_styles(pkg).into_iter().map(|s| s.style_id).collect()
}

fn accumulate_template_style_counts(
    before_ids: &BTreeSet<String>,
    report: &rocx_store::StyleImportReport,
    styles_imported: &mut usize,
    styles_updated: &mut usize,
) {
    for id in &report.imported_style_ids {
        if before_ids.contains(id) {
            *styles_updated += 1;
        } else {
            *styles_imported += 1;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_template_to_one_subdoc(
    session: &EditorSession,
    entry: &SubdocApplyTarget,
    source: &MasterTemplateSource,
    opts: &TemplateApplyOptions,
    master_canon: Option<&std::path::Path>,
    updated_subdocs: &mut Vec<String>,
    skipped_locked: &mut Vec<String>,
    failed_subdocs: &mut Vec<Value>,
    styles_imported: &mut usize,
    styles_updated: &mut usize,
) -> Option<OoxmlPackage> {
    if entry.locked || session.subdoc_lock_state(&entry.rel_id) {
        skipped_locked.push(entry.target_path.clone());
        return None;
    }

    let push_fail = |failed: &mut Vec<Value>, err: String| {
        failed.push(json!({
            "target": entry.target_path,
            "error": err,
        }));
    };

    let sub_path = match resolve_subdoc_candidate_path(session, &entry.target_path) {
        Ok(p) => p,
        Err(err) => {
            push_fail(failed_subdocs, err.to_string());
            return None;
        }
    };

    match std::fs::symlink_metadata(&sub_path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                push_fail(
                    failed_subdocs,
                    format!("subdocument path `{}` cannot be a symlink", sub_path.display()),
                );
                return None;
            }
            if meta.permissions().readonly() {
                skipped_locked.push(entry.target_path.clone());
                return None;
            }
        }
        Err(err) => {
            push_fail(
                failed_subdocs,
                format!("unable to inspect `{}`: {err}", sub_path.display()),
            );
            return None;
        }
    }

    if let Err(err) = session.sandbox().resolve_write_path(&sub_path) {
        push_fail(failed_subdocs, err.to_string());
        return None;
    }

    if master_canon.is_some_and(|mc| mc == sub_path.as_path()) {
        push_fail(
            failed_subdocs,
            format!("cyclic subdocument reference detected: `{}`", entry.target_path),
        );
        return None;
    }

    let bytes = match read_bounded_file(&sub_path, session.resource_limits().max_package_bytes) {
        Ok(b) => b,
        Err(err) => {
            push_fail(failed_subdocs, err.to_string());
            return None;
        }
    };
    let (mut sub_pkg, _) = match OoxmlPackage::from_bytes(&bytes, session.resource_limits()) {
        Ok(parsed) => parsed,
        Err(err) => {
            push_fail(failed_subdocs, err.to_string());
            return None;
        }
    };
    if sub_pkg.package_kind() != PackageKind::Document {
        push_fail(
            failed_subdocs,
            format!("subdocument `{}` is not a Word document package", entry.target_path),
        );
        return None;
    }
    if check_master_writable(&sub_pkg).is_err() {
        skipped_locked.push(entry.target_path.clone());
        return None;
    }

    let before_ids = style_id_set(&sub_pkg);
    let report = match apply_template_package_with_options(
        &mut sub_pkg,
        &source.pkg,
        source.resolved_path.as_deref(),
        opts,
    ) {
        Ok(r) => r,
        Err(err) => {
            push_fail(failed_subdocs, err.to_string());
            return None;
        }
    };
    let out_bytes = match sub_pkg.to_bytes() {
        Ok(b) => b,
        Err(err) => {
            push_fail(failed_subdocs, err.to_string());
            return None;
        }
    };
    if let Err(err) = crate::sandbox::write_atomic_bytes(session.sandbox(), &sub_path, &out_bytes) {
        push_fail(failed_subdocs, err.to_string());
        return None;
    }

    accumulate_template_style_counts(&before_ids, &report, styles_imported, styles_updated);
    updated_subdocs.push(entry.target_path.clone());
    Some(sub_pkg)
}

fn exec_master_apply_template_to_all(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    check_master_writable(session.package())?;
    reject_unknown_keys(
        map,
        &[
            "templatePath",
            "overwriteExistingStyles",
            "copyTheme",
            "applyPageSetup",
            "attachTemplate",
            "updateStylesOnOpen",
            "applyToMaster",
        ],
    )?;

    let targets = collect_subdoc_apply_targets(session);
    if targets.is_empty() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "master document has no linked subdocuments".to_owned(),
        )));
    }

    let raw_template_path = opt_str(map, "templatePath")?;
    let overwrite_existing_styles = opt_bool(map, "overwriteExistingStyles")?.unwrap_or(true);
    let copy_theme = opt_bool(map, "copyTheme")?.unwrap_or(true);
    let apply_page_setup = opt_bool(map, "applyPageSetup")?.unwrap_or(false);
    let attach_template_opt = opt_bool(map, "attachTemplate")?;
    let update_styles_on_open = opt_bool(map, "updateStylesOnOpen")?;
    let apply_to_master = opt_bool(map, "applyToMaster")?.unwrap_or(raw_template_path.is_some());

    let source = load_master_template_source(session, raw_template_path)?;
    let attach_template_rel = if source.resolved_path.is_some() {
        attach_template_opt.unwrap_or(source.is_dotx)
    } else {
        false
    };
    let opts = TemplateApplyOptions {
        overwrite_existing_styles,
        import_doc_defaults: overwrite_existing_styles,
        copy_theme,
        apply_page_setup,
        attach_template_rel,
        update_styles_on_open,
    };

    let mut styles_imported = 0usize;
    let mut styles_updated = 0usize;

    let next_master = if apply_to_master {
        let mut cloned = session.package().clone();
        let before_ids = style_id_set(&cloned);
        let report = apply_template_package_with_options(
            &mut cloned,
            &source.pkg,
            source.resolved_path.as_deref(),
            &opts,
        )?;
        accumulate_template_style_counts(
            &before_ids,
            &report,
            &mut styles_imported,
            &mut styles_updated,
        );
        Some(cloned)
    } else {
        None
    };

    let master_canon = session
        .lifecycle()
        .source_path
        .as_deref()
        .and_then(|p| std::fs::canonicalize(p).ok());

    let mut updated_subdocs = Vec::new();
    let mut skipped_locked = Vec::new();
    let mut failed_subdocs = Vec::new();
    let mut expanded_updates: Vec<(String, OoxmlPackage)> = Vec::new();

    for target in &targets {
        if let Some(updated_disk_pkg) = apply_template_to_one_subdoc(
            session,
            target,
            &source,
            &opts,
            master_canon.as_deref(),
            &mut updated_subdocs,
            &mut skipped_locked,
            &mut failed_subdocs,
            &mut styles_imported,
            &mut styles_updated,
        ) && session.is_master_expanded()
        {
            if target.dirty {
                if let Some(orig) = session
                    .master_expansion_state()
                    .entries
                    .iter()
                    .find(|e| e.rel_id == target.rel_id)
                    .map(|e| e.original_package.clone())
                {
                    let mut next_orig = orig;
                    apply_template_package_with_options(
                        &mut next_orig,
                        &source.pkg,
                        source.resolved_path.as_deref(),
                        &opts,
                    )?;
                    expanded_updates.push((target.rel_id.clone(), next_orig));
                }
            } else {
                expanded_updates.push((target.rel_id.clone(), updated_disk_pkg));
            }
        }
    }

    if let Some(master_pkg) = next_master {
        if session.is_master_expanded() {
            let mut next_state = session.master_expansion_state().clone();
            for (rel_id, updated_orig) in expanded_updates {
                if let Some(entry) = next_state.entries.iter_mut().find(|e| e.rel_id == rel_id) {
                    entry.original_package = updated_orig;
                }
            }
            session.replace_package_with_master_state(
                master_pkg,
                next_state,
                TransactionOptions::interactive(),
            )?;
        } else {
            session.replace_package_in_tx(master_pkg, TransactionOptions::interactive())?;
        }
        session.invalidate_layout();
    } else if session.is_master_expanded() && !expanded_updates.is_empty() {
        for (rel_id, updated_orig) in expanded_updates {
            session.update_expanded_subdoc_original_package(&rel_id, updated_orig);
        }
        session.invalidate_layout();
    }

    Ok((
        apply_to_master,
        json!({
            "masterUpdated": apply_to_master,
            "updatedSubdocs": updated_subdocs,
            "skippedLocked": skipped_locked,
            "failedSubdocs": failed_subdocs,
            "stylesImported": styles_imported,
            "stylesUpdated": styles_updated,
        }),
    ))
}

fn register_bibliography_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "bibliography.listSources",
        false,
        false,
        can_always_hf_state,
        exec_bibliography_list_sources,
    );
    register_cmd(
        entries,
        "bibliography.upsertSource",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_bibliography_upsert_source,
    );
    register_cmd(
        entries,
        "bibliography.deleteSource",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_bibliography_delete_source,
    );
    register_cmd(
        entries,
        "bibliography.setStyle",
        true,
        true,
        can_edit_bib_lifecycle,
        exec_bibliography_set_style,
    );
    register_cmd(
        entries,
        "bibliography.insertCitation",
        true,
        true,
        can_edit_sel,
        exec_bibliography_insert_citation,
    );
    register_cmd(
        entries,
        "bibliography.insertBibliography",
        true,
        true,
        can_body_only_toc,
        exec_bibliography_insert_bibliography,
    );
    register_cmd(
        entries,
        "bibliography.updateBibliography",
        true,
        true,
        can_edit_sel,
        exec_bibliography_update_bibliography,
    );
}

fn register_table_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "table.insert",
        true,
        true,
        can_edit_sel,
        exec_table_insert,
    );
    register_cmd(
        entries,
        "table.insertRow",
        true,
        true,
        can_in_table,
        exec_table_insert_row,
    );
    register_cmd(
        entries,
        "table.deleteRow",
        true,
        true,
        can_in_table,
        exec_table_delete_row,
    );
    register_cmd(
        entries,
        "table.insertColumn",
        true,
        true,
        can_in_table,
        exec_table_insert_col,
    );
    register_cmd(
        entries,
        "table.deleteColumn",
        true,
        true,
        can_in_table,
        exec_table_delete_col,
    );
    register_cmd(
        entries,
        "table.mergeCells",
        true,
        true,
        can_merge_cells,
        exec_table_merge_cells,
    );
    register_cmd(
        entries,
        "table.splitCell",
        true,
        true,
        can_in_table,
        exec_table_split_cell,
    );
    register_cmd(
        entries,
        "table.columnWidths",
        true,
        true,
        can_in_table,
        exec_table_col_widths,
    );
    register_cmd(
        entries,
        "table.cellBorders",
        true,
        true,
        can_in_table,
        exec_table_cell_borders,
    );
    register_cmd(
        entries,
        "table.cellFill",
        true,
        true,
        can_in_table,
        exec_table_cell_fill,
    );
    register_cmd(
        entries,
        "table.cellAlign",
        true,
        true,
        can_in_table,
        exec_table_cell_align,
    );
    register_cmd(
        entries,
        "table.properties",
        true,
        true,
        can_in_table,
        exec_table_properties,
    );
    register_cmd(
        entries,
        "table.rowHeight",
        true,
        true,
        can_in_table,
        exec_table_row_height,
    );
    register_cmd(
        entries,
        "table.advancedProperties",
        true,
        true,
        can_in_table,
        exec_table_advanced_properties,
    );
    register_cmd(
        entries,
        "table.rowProperties",
        true,
        true,
        can_in_table,
        exec_table_row_properties,
    );
    register_cmd(
        entries,
        "table.columnProperties",
        true,
        true,
        can_in_table,
        exec_table_column_properties,
    );
    register_cmd(
        entries,
        "table.cellProperties",
        true,
        true,
        can_in_table,
        exec_table_cell_properties,
    );
    register_cmd(
        entries,
        "table.distributeColumns",
        true,
        true,
        can_in_table,
        exec_table_distribute_columns,
    );
    register_cmd(
        entries,
        "table.distributeRows",
        true,
        true,
        can_in_table,
        exec_table_distribute_rows,
    );
    register_cmd(
        entries,
        "table.formula",
        true,
        true,
        can_in_table,
        exec_table_formula,
    );
    register_cmd(
        entries,
        "table.refreshFormulas",
        true,
        true,
        can_in_table,
        exec_table_refresh_formulas,
    );
    register_cmd(
        entries,
        "table.sort",
        true,
        true,
        can_in_table,
        exec_table_sort,
    );
    register_cmd(
        entries,
        "table.convertTextToTable",
        true,
        true,
        can_edit_sel,
        exec_convert_text_to_table,
    );
    register_cmd(
        entries,
        "table.convertTableToText",
        true,
        true,
        can_in_table,
        exec_convert_table_to_text,
    );
}

fn register_insert_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "insert.hyperlink",
        true,
        true,
        can_edit_sel,
        exec_insert_hyperlink,
    );
    register_cmd(
        entries,
        "insert.removeHyperlink",
        true,
        true,
        can_edit_sel,
        exec_remove_hyperlink,
    );
    register_cmd(
        entries,
        "insert.bookmark",
        true,
        true,
        can_edit_sel,
        exec_insert_bookmark,
    );
    register_cmd(
        entries,
        "insert.deleteBookmark",
        true,
        true,
        can_edit_sel,
        exec_delete_bookmark,
    );
    register_cmd(
        entries,
        "insert.pageField",
        true,
        true,
        can_edit_sel,
        exec_insert_page_field,
    );
    register_cmd(
        entries,
        "insert.equation",
        true,
        true,
        can_edit_sel,
        exec_insert_equation,
    );
    register_cmd(
        entries,
        "insert.removeEquation",
        true,
        true,
        can_edit_sel,
        exec_remove_equation,
    );
    register_cmd(
        entries,
        "equation.update",
        true,
        true,
        can_edit_sel,
        exec_equation_update,
    );
    register_cmd(
        entries,
        "equation.inspect",
        false,
        false,
        can_always_hf_state,
        exec_equation_inspect,
    );
    register_cmd(
        entries,
        "insert.toc",
        true,
        true,
        can_body_only_toc,
        exec_insert_toc,
    );
    register_cmd(
        entries,
        "insert.caption",
        true,
        true,
        can_edit_sel,
        exec_insert_caption,
    );
    register_cmd(
        entries,
        "insert.tableOfFigures",
        true,
        true,
        can_body_only_toc,
        exec_insert_table_of_figures,
    );
    register_cmd(
        entries,
        "insert.crossReference",
        true,
        true,
        can_edit_sel,
        exec_insert_cross_reference,
    );
    register_cmd(
        entries,
        "insert.markTcEntry",
        true,
        true,
        can_edit_sel,
        exec_insert_mark_tc_entry,
    );
    register_cmd(
        entries,
        "insert.markIndexEntry",
        true,
        true,
        can_edit_sel,
        exec_insert_mark_index_entry,
    );
    register_cmd(
        entries,
        "insert.index",
        true,
        true,
        can_body_only_toc,
        exec_insert_index,
    );
    register_cmd(
        entries,
        "index.applyConcordance",
        true,
        true,
        can_edit_sel,
        exec_index_apply_concordance,
    );
    register_cmd(
        entries,
        "fields.updateAll",
        true,
        true,
        can_edit_sel,
        exec_fields_update_all,
    );
    register_cmd(
        entries,
        "insert.watermark",
        true,
        true,
        can_edit_sel,
        exec_insert_watermark,
    );
    register_cmd(
        entries,
        "design.pageColor",
        true,
        true,
        can_edit_sel,
        exec_design_page_color,
    );
    register_cmd(
        entries,
        "insert.headerFooter",
        true,
        true,
        can_edit_sel,
        exec_insert_header_footer,
    );
    register_cmd(
        entries,
        "headerFooter.state",
        false,
        false,
        can_always_hf_state,
        exec_header_footer_state,
    );
    register_cmd(
        entries,
        "insert.footnote",
        true,
        true,
        can_body_only_note,
        exec_insert_footnote,
    );
    register_cmd(
        entries,
        "insert.endnote",
        true,
        true,
        can_body_only_note,
        exec_insert_endnote,
    );
    register_cmd(
        entries,
        "insert.contentControl",
        true,
        true,
        can_edit_sel,
        exec_insert_content_control,
    );
    register_cmd(
        entries,
        "insert.setContentControlValue",
        true,
        true,
        can_edit_sdt,
        exec_set_content_control_value,
    );
    register_cmd(
        entries,
        "form.setProperties",
        true,
        true,
        can_edit_sel,
        exec_form_set_properties,
    );
    register_cmd(
        entries,
        "form.removeControl",
        true,
        true,
        can_edit_sel,
        exec_form_remove_control,
    );
    register_cmd(
        entries,
        "form.toggleCheckbox",
        true,
        true,
        can_toggle_form_control,
        exec_form_toggle_checkbox,
    );
    register_cmd(
        entries,
        "form.listControls",
        false,
        false,
        can_always_hf_state,
        exec_form_list_controls,
    );
    register_cmd(
        entries,
        "form.validateAll",
        false,
        false,
        can_always_hf_state,
        exec_form_validate_all,
    );
    register_cmd(
        entries,
        "form.nextField",
        false,
        false,
        can_always_hf_state,
        exec_form_next_field,
    );
    register_cmd(
        entries,
        "form.prevField",
        false,
        false,
        can_always_hf_state,
        exec_form_prev_field,
    );
    register_cmd(
        entries,
        "form.designMode",
        false,
        false,
        can_form_design_mode,
        exec_form_design_mode,
    );
    register_cmd(
        entries,
        "insert.legacyCheckbox",
        true,
        true,
        can_toggle_form_control,
        exec_legacy_checkbox,
    );
    register_cmd(
        entries,
        "insert.legacyDropdown",
        true,
        true,
        can_edit_sel,
        exec_legacy_dropdown,
    );
    register_cmd(
        entries,
        "insert.legacyTextDefault",
        true,
        true,
        can_edit_sel,
        exec_legacy_text_default,
    );
    register_cmd(
        entries,
        "insert.legacyFormField",
        true,
        true,
        can_edit_sel,
        exec_insert_legacy_form_field,
    );
    register_cmd(
        entries,
        "form.insertRepeatingSectionItem",
        true,
        true,
        can_edit_sdt,
        exec_insert_repeating_section_item,
    );
    register_cmd(
        entries,
        "form.duplicateRepeatingSectionItem",
        true,
        true,
        can_edit_sdt,
        exec_duplicate_repeating_section_item,
    );
    register_cmd(
        entries,
        "form.removeRepeatingSectionItem",
        true,
        true,
        can_edit_sdt,
        exec_remove_repeating_section_item,
    );
    register_cmd(
        entries,
        "form.reorderRepeatingSectionItem",
        true,
        true,
        can_edit_sdt,
        exec_reorder_repeating_section_item,
    );
}

fn register_image_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "image.insert",
        true,
        true,
        can_edit_sel,
        exec_image_insert,
    );
    register_cmd(
        entries,
        "image.delete",
        true,
        true,
        can_drawing,
        exec_image_delete,
    );
    register_cmd(
        entries,
        "image.resize",
        true,
        true,
        can_drawing,
        exec_image_resize,
    );
    register_cmd(
        entries,
        "image.position",
        true,
        true,
        can_drawing,
        exec_image_position,
    );
    register_cmd(
        entries,
        "image.crop",
        true,
        true,
        can_picture_drawing,
        exec_image_crop,
    );
    register_cmd(
        entries,
        "image.wrap",
        true,
        true,
        can_drawing,
        exec_image_wrap,
    );
    register_cmd(
        entries,
        "image.metadata",
        true,
        true,
        can_drawing,
        exec_image_metadata,
    );
    register_cmd(
        entries,
        "image.altText",
        true,
        true,
        can_drawing,
        exec_image_metadata,
    );
    register_cmd(
        entries,
        "image.transform",
        true,
        true,
        can_drawing,
        exec_image_transform,
    );
    register_cmd(
        entries,
        "image.opacity",
        true,
        true,
        can_picture_drawing,
        exec_image_opacity,
    );
    register_cmd(
        entries,
        "image.replace",
        true,
        true,
        can_picture_drawing,
        exec_image_replace,
    );
    register_cmd(
        entries,
        "image.effects",
        true,
        true,
        can_picture_drawing,
        exec_image_effects,
    );
    register_cmd(
        entries,
        "image.compress",
        true,
        true,
        can_compress_images,
        exec_image_compress,
    );
}

fn register_shape_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "insert.shape",
        true,
        true,
        can_edit_sel,
        exec_insert_shape,
    );
    register_cmd(
        entries,
        "insert.textBox",
        true,
        true,
        can_edit_sel,
        exec_insert_textbox,
    );
    register_cmd(
        entries,
        "shape.style",
        true,
        true,
        can_drawing,
        exec_shape_style,
    );
    register_cmd(
        entries,
        "shape.setText",
        true,
        true,
        can_drawing,
        exec_shape_set_text,
    );
    register_cmd(
        entries,
        "shape.linkTextBox",
        true,
        true,
        can_edit_sel,
        exec_shape_link_textbox,
    );
    register_cmd(
        entries,
        "shape.unlinkTextBox",
        true,
        true,
        can_drawing,
        exec_shape_unlink_textbox,
    );
    register_cmd(
        entries,
        "shape.inspect",
        false,
        false,
        can_always_hf_state,
        exec_shape_inspect,
    );
}

fn register_smartart_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "insert.smartArt",
        true,
        true,
        can_edit_sel,
        exec_insert_smartart,
    );
    register_cmd(
        entries,
        "smartArt.update",
        true,
        true,
        can_edit_sel,
        exec_smartart_update,
    );
    register_cmd(
        entries,
        "smartArt.inspect",
        false,
        false,
        can_always_hf_state,
        exec_smartart_inspect,
    );
}

fn register_chart_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "chart.inspect",
        false,
        false,
        can_always_hf_state,
        exec_chart_inspect,
    );
    register_cmd(
        entries,
        "chart.updateSeries",
        true,
        true,
        can_edit_sel,
        exec_chart_update_series,
    );
    register_cmd(
        entries,
        "chart.setTitle",
        true,
        true,
        can_edit_sel,
        exec_chart_set_title,
    );
    register_cmd(
        entries,
        "chart.setType",
        true,
        true,
        can_edit_sel,
        exec_chart_set_type,
    );
    register_cmd(
        entries,
        "chart.setLegend",
        true,
        true,
        can_edit_sel,
        exec_chart_set_legend,
    );
    register_cmd(
        entries,
        "chart.setAxisBounds",
        true,
        true,
        can_edit_sel,
        exec_chart_set_axis_bounds,
    );
}

fn register_barcode_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "insert.barcode",
        true,
        true,
        can_edit_sel,
        exec_insert_barcode,
    );
    register_cmd(
        entries,
        "barcode.update",
        true,
        true,
        can_edit_sel,
        exec_barcode_update,
    );
    register_cmd(
        entries,
        "barcode.inspect",
        false,
        false,
        can_always_hf_state,
        exec_barcode_inspect,
    );
}

fn register_media_ole_commands(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "insert.oleObject",
        true,
        true,
        can_edit_sel,
        exec_insert_ole_object,
    );
    register_cmd(
        entries,
        "insert.media",
        true,
        true,
        can_edit_sel,
        exec_insert_media,
    );
    register_cmd(
        entries,
        "media.extract",
        false,
        false,
        can_always_hf_state,
        exec_media_extract,
    );
    register_cmd(
        entries,
        "media.remove",
        true,
        true,
        can_edit_sel,
        exec_media_remove,
    );
    register_cmd(
        entries,
        "media.update",
        true,
        true,
        can_edit_sel,
        exec_media_update,
    );
    register_cmd(
        entries,
        "media.inspect",
        false,
        false,
        can_always_hf_state,
        exec_media_inspect,
    );
}

fn can_edit_sel(session: &EditorSession) -> super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    enabled_state(false)
}

fn can_in_table(session: &EditorSession) -> super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    if resolve_table_location(session).is_some() || !session.selection().table_cells().is_empty() {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.unavailable")
    }
}

fn can_merge_cells(session: &EditorSession) -> super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    if session.selection().table_cells().len() >= 2 {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.mergeNeedsSelection")
    }
}

fn can_body_only_toc(session: &EditorSession) -> super::CanExecuteState {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return localized_disabled(session, "disabledReason.bodyOnlyToc");
    }
    can_edit_sel(session)
}

fn can_always_hf_state(_session: &EditorSession) -> super::CanExecuteState {
    enabled_state(false)
}

fn can_form_design_mode(session: &EditorSession) -> super::CanExecuteState {
    enabled_state(session.form_design_mode())
}

fn can_toggle_form_control(session: &EditorSession) -> super::CanExecuteState {
    let pkg = session.package();
    if read_tracking_settings(pkg).track_revisions {
        return localized_disabled(session, "disabledReason.trackedOnly");
    }
    let prot = read_document_protection(pkg);
    if prot.enforced
        && !matches!(
            prot.edit,
            DocumentProtectionEdit::None | DocumentProtectionEdit::Forms
        )
    {
        return localized_disabled(session, "disabledReason.viewing");
    }
    enabled_state(false)
}

fn can_edit_bib_lifecycle(session: &EditorSession) -> super::CanExecuteState {
    let pkg = session.package();
    if read_tracking_settings(pkg).track_revisions {
        return localized_disabled(session, "disabledReason.trackedOnly");
    }
    let prot = read_document_protection(pkg);
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::None => {}
            DocumentProtectionEdit::TrackedChanges => {
                return localized_disabled(session, "disabledReason.trackedOnly");
            }
            DocumentProtectionEdit::ReadOnly
            | DocumentProtectionEdit::Comments
            | DocumentProtectionEdit::Forms => {
                return localized_disabled(session, "disabledReason.viewing");
            }
        }
    }
    enabled_state(false)
}

fn can_body_only_note(session: &EditorSession) -> super::CanExecuteState {
    if !matches!(session.selection().story(), StoryScope::Body) {
        return localized_disabled(session, "disabledReason.bodyOnlyNote");
    }
    can_edit_sel(session)
}

fn can_edit_sdt(session: &EditorSession) -> super::CanExecuteState {
    if super::is_read_only_protected(session.package()) {
        return localized_disabled(session, "disabledReason.viewing");
    }
    let Some(sdt_id) = session
        .selection()
        .selected_sdt()
        .or_else(|| ancestor_sdt_id(session))
    else {
        return localized_disabled(session, "disabledReason.noContentControl");
    };
    if let Some(part) = story_part(session.package(), session.selection().story())
        && is_node_content_locked(&part.root, sdt_id, false)
    {
        return localized_disabled(session, "disabledReason.contentLocked");
    }
    enabled_state(false)
}

fn can_drawing(session: &EditorSession) -> super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    if session.selection().selected_drawing().is_some()
        && !crate::slots::selected_drawing_is_embedded_object(session)
    {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.noDrawing")
    }
}

fn can_picture_drawing(session: &EditorSession) -> super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    if session.selection().selected_drawing().is_some()
        && !crate::slots::selected_drawing_is_media_or_ole(session)
    {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.noDrawing")
    }
}

pub(crate) fn package_has_any_picture_drawing(pkg: &OoxmlPackage) -> bool {
    fn has_blip(elem: &OoxmlElement) -> bool {
        if elem.kind == NodeKind::PictureBlip {
            return true;
        }
        elem.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|ce| has_blip(ce))
    }
    pkg.parts()
        .values()
        .any(|p| !p.part_id.as_str().ends_with(".rels") && has_blip(&p.root))
}

fn can_compress_images(session: &EditorSession) -> super::CanExecuteState {
    if let Some(key) = check_selection_editable(session) {
        return localized_disabled(session, key);
    }
    if crate::slots::selected_drawing_is_media_or_ole(session) {
        return localized_disabled(session, "disabledReason.noDrawing");
    }
    if session.selection().selected_drawing().is_some() || session.cached_has_any_picture_drawing()
    {
        enabled_state(false)
    } else {
        localized_disabled(session, "disabledReason.noDrawing")
    }
}

fn exec_table_insert(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let rows = opt_usize(map, "rows")?.unwrap_or(2);
    let cols = opt_usize(map, "cols")?.unwrap_or(2);
    let insert_after = opt_bool(map, "insertAfter")?.unwrap_or(true);
    let anchor_block_id = opt_node_id(map, "anchorBlockId")?
        .unwrap_or(session.ordered_selection().start.paragraph_id);
    let style_id = opt_str(map, "styleId")?.map(ToOwned::to_owned);
    let column_widths_twips = parse_opt_i32_list(map, "columnWidthsTwips")?;
    let story = session.selection().story().clone();

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertTable {
            anchor_block_id,
            insert_after,
            rows,
            cols,
            column_widths_twips,
            style_id,
        }],
        TransactionOptions::interactive(),
    )?;

    let (table_id, cell_ids, first_para) = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        let table_id = change
            .created_nodes
            .iter()
            .copied()
            .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.is_wml("tbl")))
            .ok_or_else(|| CommandError::BadRequest("inserted table missing".to_owned()))?;
        let tbl_elem = find_element_in_part(part, table_id)
            .ok_or_else(|| CommandError::BadRequest("inserted table missing".to_owned()))?;
        let mut cells = Vec::new();
        collect_table_cell_ids(tbl_elem, &mut cells);
        let first_p = cells
            .first()
            .and_then(|&cid| find_element_in_part(part, cid).and_then(first_paragraph_inside));
        (table_id, cells, first_p)
    };

    if let Some(pid) = first_para {
        let part_id = session.selection().part_id().clone();
        session.set_selection(DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id,
                paragraph_id: pid,
                utf16_offset: 0,
            },
        ))?;
    }
    let cell_u64s: Vec<u64> = cell_ids.iter().map(|c| c.0).collect();
    Ok((true, json!({ "tableId": table_id.0, "cellIds": cell_u64s })))
}

fn exec_table_insert_row(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.as_ref().map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let after = opt_bool(map, "after")?.unwrap_or(true);
    let row_index = opt_usize(map, "rowIndex")?
        .or_else(|| loc.as_ref().map(|l| l.row_index + usize::from(after)))
        .ok_or_else(|| CommandError::BadRequest("missing `rowIndex`".to_owned()))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::InsertTableRow {
            table_id,
            row_index,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_table_delete_row(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let row_id = opt_node_id(map, "rowId")?
        .or_else(|| loc.map(|l| l.row_id))
        .ok_or_else(|| CommandError::BadRequest("missing `rowId`".to_owned()))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::DeleteTableRow { row_id }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_table_insert_col(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.as_ref().map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let after = opt_bool(map, "after")?.unwrap_or(true);
    let col_index = opt_usize(map, "colIndex")?
        .or_else(|| loc.as_ref().map(|l| l.col_index + usize::from(after)))
        .ok_or_else(|| CommandError::BadRequest("missing `colIndex`".to_owned()))?;
    let width_twips = opt_i32(map, "widthTwips")?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::InsertTableColumn {
            table_id,
            col_index,
            width_twips,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_table_delete_col(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.as_ref().map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let col_index = opt_usize(map, "colIndex")?
        .or_else(|| loc.map(|l| l.col_index))
        .ok_or_else(|| CommandError::BadRequest("missing `colIndex`".to_owned()))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::DeleteTableColumn {
            table_id,
            col_index,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_table_merge_cells(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let cell_ids = opt_node_id_list(map, "cellIds")?
        .unwrap_or_else(|| session.selection().table_cells().to_vec());
    if cell_ids.len() < 2 {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.mergeNeedsSelection"),
        )));
    }
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::MergeTableCells { table_id, cell_ids }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_table_split_cell(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let cell_id = opt_node_id(map, "cellId")?
        .or_else(|| session.selection().table_cells().first().copied())
        .or_else(|| loc.map(|l| l.cell_id))
        .ok_or_else(|| CommandError::BadRequest("missing `cellId`".to_owned()))?;
    let rows = opt_usize(map, "rows")?.unwrap_or(1);
    let cols = opt_usize(map, "cols")?.unwrap_or(2);
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SplitTableCell {
            cell_id,
            rows,
            cols,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_table_col_widths(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let widths_twips = parse_opt_i32_list(map, "widthsTwips")?
        .ok_or_else(|| CommandError::BadRequest("missing `widthsTwips`".to_owned()))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetTableColumnWidths {
            table_id,
            widths_twips,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_table_cell_borders(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let cell_ids = resolve_target_cell_ids(session, map)?;
    let borders = parse_table_borders(map.get("borders"))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetTableCellBorders { cell_ids, borders }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_table_cell_fill(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let cell_ids = resolve_target_cell_ids(session, map)?;
    let fill_hex = match opt_str(map, "fillHex")?.or(opt_str(map, "fill")?) {
        None | Some("clear") | Some("auto") => None,
        Some(raw) => Some(validate_hex_or_auto(raw)?),
    };
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetTableCellFill { cell_ids, fill_hex }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn parse_v_align_str(s: &str) -> Result<TableCellVerticalAlignment, CommandError> {
    match s {
        "top" => Ok(TableCellVerticalAlignment::Top),
        "center" => Ok(TableCellVerticalAlignment::Center),
        "bottom" => Ok(TableCellVerticalAlignment::Bottom),
        other => Err(CommandError::BadRequest(format!(
            "unsupported cell alignment `{other}`"
        ))),
    }
}

fn parse_h_align_str(s: &str) -> Result<TableCellHorizontalAlignment, CommandError> {
    match s {
        "left" => Ok(TableCellHorizontalAlignment::Left),
        "center" => Ok(TableCellHorizontalAlignment::Center),
        "right" => Ok(TableCellHorizontalAlignment::Right),
        "both" | "justify" => Ok(TableCellHorizontalAlignment::Both),
        other => Err(CommandError::BadRequest(format!(
            "unsupported cell horizontal alignment `{other}`"
        ))),
    }
}

fn parse_v_align_double_opt(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<TableCellVerticalAlignment>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(parse_v_align_str(s)?))),
        Some(_) => Err(CommandError::BadRequest(format!(
            "`{key}` must be string or null"
        ))),
    }
}

fn parse_h_align_opt(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<TableCellHorizontalAlignment>, CommandError> {
    opt_str(map, key)?.map(parse_h_align_str).transpose()
}

fn parse_width_unit_str(s: &str) -> Result<TableWidthUnit, CommandError> {
    match s {
        "auto" => Ok(TableWidthUnit::Auto),
        "dxa" => Ok(TableWidthUnit::Dxa),
        "pct" => Ok(TableWidthUnit::Pct),
        other => Err(CommandError::BadRequest(format!(
            "unsupported width unit `{other}`"
        ))),
    }
}

fn parse_table_width_pair(
    map: &serde_json::Map<String, Value>,
    val_key: &str,
    unit_key: &str,
) -> Result<Option<(i32, TableWidthUnit)>, CommandError> {
    let val = opt_i32(map, val_key)?;
    let unit = opt_str(map, unit_key)?
        .map(parse_width_unit_str)
        .transpose()?;
    match (val, unit) {
        (None, None) => Ok(None),
        (Some(v), Some(u)) => Ok(Some((v, u))),
        (Some(v), None) => Ok(Some((v, TableWidthUnit::Dxa))),
        (None, Some(TableWidthUnit::Auto)) => Ok(Some((0, TableWidthUnit::Auto))),
        (None, Some(_)) => Err(CommandError::BadRequest(format!(
            "`{val_key}` is required when `{unit_key}` is dxa or pct"
        ))),
    }
}

fn parse_table_align_double_opt(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<TableAlignment>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => match s.as_str() {
            "left" => Ok(Some(Some(TableAlignment::Left))),
            "center" => Ok(Some(Some(TableAlignment::Center))),
            "right" => Ok(Some(Some(TableAlignment::Right))),
            other => Err(CommandError::BadRequest(format!(
                "unsupported table alignment `{other}`"
            ))),
        },
        Some(_) => Err(CommandError::BadRequest(format!(
            "`{key}` must be string or null"
        ))),
    }
}

fn parse_margins_obj(val: &Value) -> Result<TableCellMarginsSpec, CommandError> {
    let obj = val
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("margins must be object".to_owned()))?;
    reject_unknown_keys(obj, &["top", "bottom", "left", "right"])?;
    Ok(TableCellMarginsSpec {
        top: opt_u32(obj, "top")?,
        bottom: opt_u32(obj, "bottom")?,
        left: opt_u32(obj, "left")?,
        right: opt_u32(obj, "right")?,
    })
}

fn parse_margins_double_opt(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<TableCellMarginsSpec>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => Ok(Some(Some(parse_margins_obj(v)?))),
    }
}

fn parse_look_obj(val: &Value) -> Result<TableLookSpec, CommandError> {
    let obj = val
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("`look` must be object".to_owned()))?;
    reject_unknown_keys(
        obj,
        &[
            "firstRow",
            "lastRow",
            "firstColumn",
            "lastColumn",
            "noHBand",
            "noVBand",
        ],
    )?;
    Ok(TableLookSpec {
        first_row: opt_bool(obj, "firstRow")?.unwrap_or(false),
        last_row: opt_bool(obj, "lastRow")?.unwrap_or(false),
        first_column: opt_bool(obj, "firstColumn")?.unwrap_or(false),
        last_column: opt_bool(obj, "lastColumn")?.unwrap_or(false),
        no_h_band: opt_bool(obj, "noHBand")?.unwrap_or(false),
        no_v_band: opt_bool(obj, "noVBand")?.unwrap_or(false),
    })
}

fn parse_floating_pos_double_opt(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<TableFloatingPositionSpec>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => {
            let obj = v.as_object().ok_or_else(|| {
                CommandError::BadRequest("`floatingPosition` must be object or null".to_owned())
            })?;
            reject_unknown_keys(
                obj,
                &[
                    "horzAnchor",
                    "vertAnchor",
                    "tblpX",
                    "tblpY",
                    "tblpXSpec",
                    "tblpYSpec",
                    "leftFromText",
                    "rightFromText",
                    "topFromText",
                    "bottomFromText",
                    "overlap",
                ],
            )?;
            Ok(Some(Some(TableFloatingPositionSpec {
                horz_anchor: opt_str(obj, "horzAnchor")?.map(str::to_owned),
                vert_anchor: opt_str(obj, "vertAnchor")?.map(str::to_owned),
                tblp_x: opt_i32(obj, "tblpX")?,
                tblp_y: opt_i32(obj, "tblpY")?,
                tblp_x_spec: opt_str(obj, "tblpXSpec")?.map(str::to_owned),
                tblp_y_spec: opt_str(obj, "tblpYSpec")?.map(str::to_owned),
                left_from_text: opt_u32(obj, "leftFromText")?,
                right_from_text: opt_u32(obj, "rightFromText")?,
                top_from_text: opt_u32(obj, "topFromText")?,
                bottom_from_text: opt_u32(obj, "bottomFromText")?,
                overlap: opt_str(obj, "overlap")?.map(str::to_owned),
            })))
        }
    }
}

fn exec_table_cell_align(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let cell_ids = resolve_target_cell_ids(session, map)?;
    let has_v = map.contains_key("align");
    let alignment = match opt_str(map, "align")? {
        None => None,
        Some(s) => Some(parse_v_align_str(s)?),
    };
    let h_align = parse_h_align_opt(map, "hAlign")?;
    let story = session.selection().story().clone();
    let op = if let Some(h) = h_align {
        TreeDocOp::SetTableCellProperties {
            cell_ids,
            width: None,
            margins: None,
            wrap_text: None,
            v_align: has_v.then_some(alignment),
            h_align: Some(h),
        }
    } else {
        TreeDocOp::SetTableCellVerticalAlignment {
            cell_ids,
            alignment,
        }
    };
    session.transact_story(story, [op], TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

fn exec_table_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let style_id = parse_double_opt_str(map, "styleId")?;
    let alignment = match map.get("alignment") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(Value::String(s)) => Some(Some(match s.as_str() {
            "left" => TableAlignment::Left,
            "center" => TableAlignment::Center,
            "right" => TableAlignment::Right,
            other => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported table alignment `{other}`"
                )));
            }
        })),
        Some(_) => {
            return Err(CommandError::BadRequest(
                "`alignment` must be string or null".to_owned(),
            ));
        }
    };
    let width_twips = match map.get("widthTwips") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => Some(Some(
            i32::try_from(v.as_i64().ok_or_else(|| {
                CommandError::BadRequest("`widthTwips` must be integer or null".to_owned())
            })?)
            .map_err(|_| CommandError::BadRequest("`widthTwips` out of i32 range".to_owned()))?,
        )),
    };
    let borders = if map.contains_key("borders") {
        Some(parse_table_borders(map.get("borders"))?)
    } else {
        None
    };
    let header_row_count = opt_usize(map, "headerRowCount")?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetTableProperties {
            table_id,
            style_id,
            alignment,
            width_twips,
            borders,
            header_row_count,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn parse_row_height_twips(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<i32>, CommandError> {
    let twips = opt_i32(map, "heightTwips")?;
    let pt_opt = opt_f64(map, "heightPt")?;
    match (twips, pt_opt) {
        (Some(_), Some(_)) => Err(CommandError::BadRequest(
            "pass either `heightTwips` or `heightPt`, not both".to_owned(),
        )),
        (Some(h), None) => {
            if !(0..=31_680).contains(&h) {
                return Err(CommandError::BadRequest(format!(
                    "`heightTwips` ({h}) must be in 0..=31680"
                )));
            }
            Ok(Some(h))
        }
        (None, Some(pt)) => {
            if !pt.is_finite() || !(0.0..=1_584.0).contains(&pt) {
                return Err(CommandError::BadRequest(format!(
                    "`heightPt` ({pt}) must be finite in 0.0..=1584.0"
                )));
            }
            #[allow(clippy::cast_possible_truncation)]
            Ok(Some((pt * 20.0).round() as i32))
        }
        (None, None) => Ok(None),
    }
}

fn parse_row_height_rule(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<TableRowHeightRule>, CommandError> {
    match opt_str(map, "rule")? {
        None => Ok(None),
        Some("exact" | "Exact") => Ok(Some(TableRowHeightRule::Exact)),
        Some("atLeast" | "AtLeast" | "at_least") => Ok(Some(TableRowHeightRule::AtLeast)),
        Some("auto" | "Auto") => Ok(Some(TableRowHeightRule::Auto)),
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported row height rule `{other}`"
        ))),
    }
}

fn collect_story_paragraphs_into(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.is_wml("p") {
        out.push(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_story_paragraphs_into(ce, out);
        }
    }
}

fn exec_table_row_height(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["rowId", "heightTwips", "heightPt", "rule"])?;
    ensure_selection_editable(session)?;
    if !map.contains_key("heightTwips")
        && !map.contains_key("heightPt")
        && !map.contains_key("rule")
    {
        return Err(CommandError::BadRequest(
            "table.rowHeight requires `heightTwips`, `heightPt`, or `rule`".to_owned(),
        ));
    }

    let loc = resolve_table_location(session);
    let row_id = opt_node_id(map, "rowId")?
        .or_else(|| loc.map(|l| l.row_id))
        .ok_or_else(|| CommandError::BadRequest("missing `rowId`".to_owned()))?;
    let height_twips = parse_row_height_twips(map)?;
    let rule = parse_row_height_rule(map)?;
    let story = session.selection().story().clone();
    let (part_id, part) = story_part_and_id(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let row_elem = find_element_in_part(part, row_id).ok_or(StoreRejection::NodeNotFound)?;
    if is_node_content_locked(&part.root, row_id, false) {
        return Err(CommandError::Rejected(StoreRejection::ContentControlLocked));
    }
    let mut row_paras = Vec::new();
    collect_story_paragraphs_into(row_elem, &mut row_paras);
    if row_paras.is_empty() {
        row_paras.push(row_id);
    }
    check_paragraphs_unprotected(session, &story, &part_id, &part.root, &row_paras)?;

    let change = session.transact_story(
        story,
        [TreeDocOp::SetTableRowHeight {
            row_id,
            height_twips,
            rule,
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((
        changed,
        json!({
            "rowId": row_id.0,
            "heightTwips": height_twips,
            "rule": rule.map(TableRowHeightRule::as_wml_str),
        }),
    ))
}

fn resolve_target_row_ids(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<Vec<NodeId>, CommandError> {
    if let Some(ids) = opt_node_id_list(map, "rowIds")? {
        return Ok(ids);
    }
    if let Some(rid) = opt_node_id(map, "rowId")? {
        return Ok(vec![rid]);
    }
    if let Some(loc) = resolve_table_location(session) {
        return Ok(vec![loc.row_id]);
    }
    Err(CommandError::BadRequest(
        "missing `rowId` or `rowIds`".to_owned(),
    ))
}

fn exec_table_advanced_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "tableId",
            "styleId",
            "alignment",
            "widthVal",
            "widthTwips",
            "widthUnit",
            "autoFit",
            "indentTwips",
            "look",
            "defaultCellMargins",
            "cellSpacingTwips",
            "floatingPosition",
            "caption",
            "description",
            "borders",
            "headerRowCount",
            "bidiVisual",
        ],
    )?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;

    let style_id = parse_double_opt_str(map, "styleId")?;
    let alignment = parse_table_align_double_opt(map, "alignment")?;
    let borders = if map.contains_key("borders") {
        Some(parse_table_borders(map.get("borders"))?)
    } else {
        None
    };
    let header_row_count = opt_usize(map, "headerRowCount")?;

    let width = if map.contains_key("widthVal") || map.contains_key("widthUnit") {
        parse_table_width_pair(map, "widthVal", "widthUnit")?
    } else {
        match map.get("widthTwips") {
            None => None,
            Some(Value::Null) => Some((0, TableWidthUnit::Auto)),
            Some(v) => {
                let w = i32::try_from(v.as_i64().ok_or_else(|| {
                    CommandError::BadRequest("`widthTwips` must be integer or null".to_owned())
                })?)
                .map_err(|_| {
                    CommandError::BadRequest("`widthTwips` out of i32 range".to_owned())
                })?;
                Some((w, TableWidthUnit::Dxa))
            }
        }
    };
    let auto_fit = opt_bool(map, "autoFit")?;
    let indent_twips = opt_i32(map, "indentTwips")?;
    let look = map.get("look").map(parse_look_obj).transpose()?;
    let default_cell_margins = map
        .get("defaultCellMargins")
        .map(parse_margins_obj)
        .transpose()?;
    let cell_spacing_twips = match map.get("cellSpacingTwips") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => {
            let sp = u32::try_from(v.as_u64().ok_or_else(|| {
                CommandError::BadRequest("`cellSpacingTwips` must be uint or null".to_owned())
            })?)
            .map_err(|_| {
                CommandError::BadRequest("`cellSpacingTwips` out of u32 range".to_owned())
            })?;
            Some(Some(sp))
        }
    };
    let floating_position = parse_floating_pos_double_opt(map, "floatingPosition")?;
    let caption = parse_double_opt_str(map, "caption")?;
    let description = parse_double_opt_str(map, "description")?;
    let bidi_visual = opt_bool(map, "bidiVisual")?;

    let mut ops = Vec::new();
    if style_id.is_some() || alignment.is_some() || borders.is_some() || header_row_count.is_some()
    {
        ops.push(TreeDocOp::SetTableProperties {
            table_id,
            style_id,
            alignment,
            width_twips: None,
            borders,
            header_row_count,
        });
    }
    if look.is_some()
        || auto_fit.is_some()
        || width.is_some()
        || indent_twips.is_some()
        || default_cell_margins.is_some()
        || cell_spacing_twips.is_some()
        || floating_position.is_some()
        || caption.is_some()
        || description.is_some()
    {
        ops.push(TreeDocOp::SetTableLookAndOptions {
            table_id,
            look,
            auto_fit,
            width,
            indent_twips,
            default_cell_margins,
            cell_spacing_twips,
            floating_position,
            caption,
            description,
        });
    }
    if let Some(bidi) = bidi_visual {
        ops.push(TreeDocOp::SetTableBidiVisual {
            table_id,
            bidi_visual: bidi,
        });
    }
    if ops.is_empty() {
        return Err(CommandError::BadRequest(
            "table.advancedProperties requires at least one property".to_owned(),
        ));
    }
    let change = session.transact_story(story, ops, TransactionOptions::interactive())?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((changed, json!({ "tableId": table_id.0 })))
}

fn exec_table_row_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "rowId",
            "rowIds",
            "heightTwips",
            "heightPt",
            "rule",
            "cantSplit",
            "allowBreak",
            "isHeader",
            "rowAlignment",
            "hAlign",
            "vAlign",
        ],
    )?;
    ensure_selection_editable(session)?;
    let row_ids = resolve_target_row_ids(session, map)?;
    let story = session.selection().story().clone();
    for &rid in &row_ids {
        check_target_node_editable(session, &story, rid)?;
    }

    let height_twips = if map.contains_key("heightTwips") && map["heightTwips"].is_null() {
        Some(None)
    } else {
        parse_row_height_twips(map)?.map(Some)
    };
    let height_rule = parse_row_height_rule(map)?;
    let cant_split = match (opt_bool(map, "cantSplit")?, opt_bool(map, "allowBreak")?) {
        (Some(_), Some(_)) => {
            return Err(CommandError::BadRequest(
                "pass either `cantSplit` or `allowBreak`, not both".to_owned(),
            ));
        }
        (Some(c), None) => Some(c),
        (None, Some(a)) => Some(!a),
        (None, None) => None,
    };
    let is_header = opt_bool(map, "isHeader")?;
    let row_alignment = parse_table_align_double_opt(map, "rowAlignment")?;
    let cell_h_align = parse_h_align_opt(map, "hAlign")?;
    let cell_v_align = parse_v_align_double_opt(map, "vAlign")?;

    let change = session.transact_story(
        story,
        [TreeDocOp::SetTableRowProperties {
            row_ids: row_ids.clone(),
            height_twips,
            height_rule,
            cant_split,
            is_header,
            row_alignment,
            cell_h_align,
            cell_v_align,
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((changed, json!({ "rowCount": row_ids.len() })))
}

fn exec_table_column_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "tableId",
            "colIndex",
            "widthVal",
            "widthUnit",
            "hAlign",
            "vAlign",
        ],
    )?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.as_ref().map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let col_index = opt_usize(map, "colIndex")?
        .or_else(|| loc.as_ref().map(|l| l.col_index))
        .ok_or_else(|| CommandError::BadRequest("missing `colIndex`".to_owned()))?;
    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;

    let width = parse_table_width_pair(map, "widthVal", "widthUnit")?;
    let cell_h_align = parse_h_align_opt(map, "hAlign")?;
    let cell_v_align = parse_v_align_double_opt(map, "vAlign")?;

    let change = session.transact_story(
        story,
        [TreeDocOp::SetTableColumnProperties {
            table_id,
            col_index,
            width,
            cell_h_align,
            cell_v_align,
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((
        changed,
        json!({ "tableId": table_id.0, "colIndex": col_index }),
    ))
}

fn exec_table_cell_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "cellIds",
            "widthVal",
            "widthUnit",
            "margins",
            "wrapText",
            "vAlign",
            "hAlign",
        ],
    )?;
    ensure_selection_editable(session)?;
    let cell_ids = resolve_target_cell_ids(session, map)?;
    let story = session.selection().story().clone();
    for &cid in &cell_ids {
        check_target_node_editable(session, &story, cid)?;
    }

    let width = parse_table_width_pair(map, "widthVal", "widthUnit")?;
    let margins = parse_margins_double_opt(map, "margins")?;
    let wrap_text = opt_bool(map, "wrapText")?;
    let v_align = parse_v_align_double_opt(map, "vAlign")?;
    let h_align = parse_h_align_opt(map, "hAlign")?;

    let change = session.transact_story(
        story,
        [TreeDocOp::SetTableCellProperties {
            cell_ids: cell_ids.clone(),
            width,
            margins,
            wrap_text,
            v_align,
            h_align,
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((changed, json!({ "cellCount": cell_ids.len() })))
}

fn exec_table_distribute_columns(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["tableId"])?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;
    let part = story_part(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let tbl = find_element_in_part(part, table_id).ok_or(StoreRejection::NodeNotFound)?;

    let existing_cols: Vec<i32> = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::TableGrid)
        .map(|grid| {
            grid.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .filter(|c| c.is_wml("gridCol"))
                .filter_map(|c| c.wml_attr("w").and_then(|s| s.parse::<i32>().ok()))
                .collect()
        })
        .unwrap_or_default();
    let num_cols = if existing_cols.is_empty() {
        tbl.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::TableRow)
            .map_or(1, |r| {
                r.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|c| c.kind == NodeKind::TableCell)
                    .count()
                    .max(1)
            })
    } else {
        existing_cols.len()
    };
    let total_w: i32 = if existing_cols.is_empty() {
        (num_cols as i32) * 2400
    } else {
        existing_cols
            .iter()
            .fold(0_i32, |acc, &w| acc.saturating_add(w.max(120)))
    };
    let base = (total_w / (num_cols as i32)).max(120);
    let rem = (total_w % (num_cols as i32)).max(0) as usize;
    let widths_twips: Vec<i32> = (0..num_cols)
        .map(|i| base + if i < rem { 1 } else { 0 })
        .collect();

    let change = session.transact_story(
        story,
        [TreeDocOp::SetTableColumnWidths {
            table_id,
            widths_twips: widths_twips.clone(),
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((
        changed,
        json!({ "tableId": table_id.0, "widthsTwips": widths_twips }),
    ))
}

fn exec_table_distribute_rows(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["tableId", "rowIds"])?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;
    let part = story_part(session.package(), &story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let tbl = find_element_in_part(part, table_id).ok_or(StoreRejection::NodeNotFound)?;

    let all_rows: Vec<_> = tbl
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind == NodeKind::TableRow)
        .collect();
    let target_ids = if let Some(ids) = opt_node_id_list(map, "rowIds")? {
        ids
    } else {
        all_rows.iter().map(|r| r.id).collect()
    };
    let target_set: BTreeSet<NodeId> = target_ids.iter().copied().collect();
    let max_h = all_rows
        .iter()
        .filter(|r| target_set.contains(&r.id))
        .filter_map(|r| {
            r.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("trPr"))
                .and_then(|pr| {
                    pr.children
                        .iter()
                        .filter_map(OoxmlNode::as_element)
                        .find(|e| e.is_wml("trHeight"))
                })
                .and_then(|h| h.wml_attr("val").and_then(|s| s.parse::<i32>().ok()))
        })
        .max()
        .unwrap_or(400)
        .max(240);

    let change = session.transact_story(
        story,
        [TreeDocOp::SetTableRowProperties {
            row_ids: target_ids.clone(),
            height_twips: Some(Some(max_h)),
            height_rule: Some(TableRowHeightRule::AtLeast),
            cant_split: None,
            is_header: None,
            row_alignment: None,
            cell_h_align: None,
            cell_v_align: None,
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((
        changed,
        json!({ "rowCount": target_ids.len(), "heightTwips": max_h }),
    ))
}

fn check_target_node_editable(
    session: &EditorSession,
    story: &StoryScope,
    target_id: NodeId,
) -> Result<(), CommandError> {
    let (part_id, part) = story_part_and_id(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let elem = find_element_in_part(part, target_id).ok_or(StoreRejection::NodeNotFound)?;
    if is_node_content_locked(&part.root, target_id, false) {
        return Err(CommandError::Rejected(StoreRejection::ContentControlLocked));
    }
    let mut paras = Vec::new();
    collect_story_paragraphs_into(elem, &mut paras);
    if paras.is_empty() {
        paras.push(target_id);
    }
    check_paragraphs_unprotected(session, story, &part_id, &part.root, &paras)
}

fn exec_table_formula(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["cellId", "formula", "numberFormat"])?;
    ensure_selection_editable(session)?;
    let formula = req_str(map, "formula")?.to_owned();
    let number_format = opt_str(map, "numberFormat")?.map(ToOwned::to_owned);
    let loc = resolve_table_location(session);
    let cell_id = opt_node_id(map, "cellId")?
        .or_else(|| session.selection().table_cells().first().copied())
        .or_else(|| loc.map(|l| l.cell_id))
        .ok_or_else(|| CommandError::BadRequest("missing `cellId`".to_owned()))?;

    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, cell_id)?;

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::SetTableCellFormula {
            cell_id,
            formula,
            number_format,
        }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    let result_text = story_part(session.package(), &story)
        .and_then(|part| find_element_in_part(part, cell_id))
        .and_then(first_paragraph_inside)
        .and_then(|pid| {
            story_part(session.package(), &story)
                .and_then(|part| find_element_in_part(part, pid))
                .map(rocx_store::project_final_paragraph_text)
        })
        .unwrap_or_default();

    Ok((
        changed,
        json!({
            "cellId": cell_id.0,
            "result": result_text,
        }),
    ))
}

fn exec_table_refresh_formulas(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["tableId"])?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;

    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;

    let change = session.transact_story(
        story,
        [TreeDocOp::RefreshTableFormulas { table_id }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((
        changed,
        json!({
            "tableId": table_id.0,
            "updatedCount": change.dirty_nodes.len(),
        }),
    ))
}

fn parse_sort_key(item: &Value) -> Result<TableSortKey, CommandError> {
    let map = item
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("each sort key must be an object".to_owned()))?;
    reject_unknown_keys(map, &["columnIndex", "sortType", "direction"])?;
    let column_index = req_usize(map, "columnIndex")?;
    let sort_type = match opt_str(map, "sortType")? {
        None | Some("text" | "Text") => TableSortType::Text,
        Some("number" | "Number") => TableSortType::Number,
        Some("date" | "Date") => TableSortType::Date,
        Some(other) => {
            return Err(CommandError::BadRequest(format!(
                "unsupported sortType `{other}`"
            )));
        }
    };
    let direction = match opt_str(map, "direction")? {
        None | Some("asc" | "ascending" | "Ascending") => TableSortDirection::Ascending,
        Some("desc" | "descending" | "Descending") => TableSortDirection::Descending,
        Some(other) => {
            return Err(CommandError::BadRequest(format!(
                "unsupported sort direction `{other}`"
            )));
        }
    };
    Ok(TableSortKey {
        column_index,
        sort_type,
        direction,
    })
}

fn exec_table_sort(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["tableId", "keys", "hasHeaderRow", "caseSensitive"])?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let raw_keys = map
        .get("keys")
        .and_then(Value::as_array)
        .ok_or_else(|| CommandError::BadRequest("missing `keys` array".to_owned()))?;
    let mut keys = Vec::with_capacity(raw_keys.len());
    for item in raw_keys {
        keys.push(parse_sort_key(item)?);
    }
    let spec = TableSortSpec {
        keys,
        has_header_row: opt_bool(map, "hasHeaderRow")?.unwrap_or(false),
        case_sensitive: opt_bool(map, "caseSensitive")?.unwrap_or(false),
    };
    spec.validate()?;

    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;

    let change = session.transact_story(
        story,
        [TreeDocOp::SortTableRows { table_id, spec }],
        TransactionOptions::interactive(),
    )?;
    let changed = change.from_revision != change.to_revision || !change.touched_parts.is_empty();
    Ok((changed, json!({ "tableId": table_id.0 })))
}

fn parse_text_table_separator(
    map: &serde_json::Map<String, Value>,
) -> Result<TextTableSeparator, CommandError> {
    match opt_str(map, "separator")? {
        None | Some("tab" | "Tab") => Ok(TextTableSeparator::Tab),
        Some("comma" | "Comma") => Ok(TextTableSeparator::Comma),
        Some("paragraph" | "Paragraph") => Ok(TextTableSeparator::Paragraph),
        Some("other" | "Other" | "custom") => {
            let raw = req_str(map, "customChar")?;
            let mut chars = raw.chars();
            let ch = chars.next().ok_or_else(|| {
                CommandError::BadRequest("`customChar` must be a single character".to_owned())
            })?;
            if chars.next().is_some() {
                return Err(CommandError::BadRequest(
                    "`customChar` must be a single character".to_owned(),
                ));
            }
            let sep = TextTableSeparator::Other(ch);
            sep.validate()
                .map_err(|e| CommandError::BadRequest(e.to_string()))?;
            Ok(sep)
        }
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported separator `{other}`"
        ))),
    }
}

fn find_parent_element(root: &OoxmlElement, target_id: NodeId) -> Option<&OoxmlElement> {
    for child in &root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.id == target_id {
            return Some(root);
        }
        if let Some(found) = find_parent_element(ce, target_id) {
            return Some(found);
        }
    }
    None
}

fn resolve_selected_contiguous_paragraphs(
    session: &EditorSession,
    story: &StoryScope,
) -> Result<Vec<NodeId>, CommandError> {
    let sel = session.ordered_selection();
    let start_id = sel.start.paragraph_id;
    let end_id = sel.end.paragraph_id;
    if start_id == end_id {
        return Ok(vec![start_id]);
    }
    let part = story_part(session.package(), story)
        .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
    let parent = find_parent_element(&part.root, start_id).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected paragraphs must share the same container".to_owned(),
        ))
    })?;
    let start_idx = parent
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.id == start_id));
    let end_idx = parent
        .children
        .iter()
        .position(|n| n.as_element().is_some_and(|e| e.id == end_id));
    let (Some(s_idx), Some(e_idx)) = (start_idx, end_idx) else {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected paragraphs must share the same container".to_owned(),
        )));
    };
    let (lo, hi) = if s_idx <= e_idx {
        (s_idx, e_idx)
    } else {
        (e_idx, s_idx)
    };
    let mut ids = Vec::new();
    for node in &parent.children[lo..=hi] {
        let Some(elem) = node.as_element() else {
            continue;
        };
        if elem.kind == NodeKind::Paragraph {
            ids.push(elem.id);
        } else if matches!(
            elem.kind,
            NodeKind::Table | NodeKind::ContentControl | NodeKind::SubDoc
        ) {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "selected paragraphs must be contiguous".to_owned(),
            )));
        }
    }
    Ok(ids)
}

fn exec_convert_text_to_table(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["paragraphIds", "separator", "customChar", "columnCount"],
    )?;
    ensure_selection_editable(session)?;
    let story = session.selection().story().clone();
    let paragraph_ids = match opt_node_id_list(map, "paragraphIds")? {
        Some(ids) => ids,
        None => resolve_selected_contiguous_paragraphs(session, &story)?,
    };
    let separator = parse_text_table_separator(map)?;
    let column_count = opt_usize(map, "columnCount")?;

    {
        let (part_id, part) = story_part_and_id(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        check_paragraphs_unprotected(session, &story, &part_id, &part.root, &paragraph_ids)?;
    }

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::ConvertTextToTable {
            paragraph_ids,
            separator,
            column_count,
        }],
        TransactionOptions::interactive(),
    )?;

    let (table_id, cell_ids, first_para) = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        let table_id = change
            .created_nodes
            .iter()
            .copied()
            .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.is_wml("tbl")))
            .ok_or_else(|| CommandError::BadRequest("converted table missing".to_owned()))?;
        let tbl_elem = find_element_in_part(part, table_id)
            .ok_or_else(|| CommandError::BadRequest("converted table missing".to_owned()))?;
        let mut cells = Vec::new();
        collect_table_cell_ids(tbl_elem, &mut cells);
        let first_p = cells
            .first()
            .and_then(|&cid| find_element_in_part(part, cid).and_then(first_paragraph_inside));
        (table_id, cells, first_p)
    };

    if let Some(pid) = first_para {
        let part_id = session.selection().part_id().clone();
        session.set_selection(DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id,
                paragraph_id: pid,
                utf16_offset: 0,
            },
        ))?;
    }
    let cell_u64s: Vec<u64> = cell_ids.iter().map(|c| c.0).collect();
    Ok((true, json!({ "tableId": table_id.0, "cellIds": cell_u64s })))
}

fn exec_convert_table_to_text(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["tableId", "separator", "customChar"])?;
    ensure_selection_editable(session)?;
    let loc = resolve_table_location(session);
    let table_id = opt_node_id(map, "tableId")?
        .or_else(|| loc.map(|l| l.table_id))
        .ok_or_else(|| CommandError::BadRequest("missing `tableId`".to_owned()))?;
    let separator = parse_text_table_separator(map)?;
    let story = session.selection().story().clone();
    check_target_node_editable(session, &story, table_id)?;

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::ConvertTableToText {
            table_id,
            separator,
        }],
        TransactionOptions::interactive(),
    )?;

    let para_ids: Vec<NodeId> = {
        let part = story_part(session.package(), &story)
            .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
        change
            .created_nodes
            .iter()
            .copied()
            .filter(|&id| {
                find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Paragraph)
            })
            .collect()
    };
    if let Some(&first_p) = para_ids.first() {
        let part_id = session.selection().part_id().clone();
        session.set_selection(DocumentSelection::collapsed(
            story,
            CaretPosition {
                part_id,
                paragraph_id: first_p,
                utf16_offset: 0,
            },
        ))?;
    }
    let para_u64s: Vec<u64> = para_ids.iter().map(|p| p.0).collect();
    Ok((true, json!({ "paragraphIds": para_u64s })))
}

fn exec_insert_hyperlink(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw_url = opt_str(map, "url")?.map(ToOwned::to_owned);
    let sanitized_url = match &raw_url {
        None => None,
        Some(u) => Some(sanitize_hyperlink_url(u).ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                "unsafe hyperlink URL rejected: `{u}`"
            )))
        })?),
    };
    let anchor = opt_str(map, "anchor")?.map(ToOwned::to_owned);
    let tooltip = opt_str(map, "tooltip")?.map(ToOwned::to_owned);
    if sanitized_url.is_none() && anchor.is_none() {
        return Err(CommandError::BadRequest(
            "insert.hyperlink requires `url` or `anchor`".to_owned(),
        ));
    }

    let story = session.selection().story().clone();
    let is_collapsed = session.selection().is_collapsed();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let explicit_start = opt_usize(map, "start")?;
    let explicit_end = opt_usize(map, "end")?;
    let display_text = opt_str(map, "text")?;

    let mut ops = Vec::new();
    let (start, end) = match (explicit_start, explicit_end) {
        (Some(s), Some(e)) => (s, e),
        _ if !is_collapsed && ordered.start.paragraph_id == ordered.end.paragraph_id => (
            u32_to_usize(ordered.start.utf16_offset),
            u32_to_usize(ordered.end.utf16_offset),
        ),
        _ => {
            let txt = display_text.ok_or_else(|| {
                CommandError::BadRequest(
                    "select range or pass `text` for insert.hyperlink".to_owned(),
                )
            })?;
            let len16 = txt.encode_utf16().count();
            if len16 == 0 {
                return Err(CommandError::BadRequest(
                    "hyperlink text cannot be empty".to_owned(),
                ));
            }
            let s = u32_to_usize(ordered.start.utf16_offset);
            ops.push(TreeDocOp::InsertText {
                paragraph_id,
                offset: s,
                text: txt.to_owned(),
            });
            (s, s + len16)
        }
    };

    ops.push(TreeDocOp::InsertHyperlink {
        paragraph_id,
        start,
        end,
        url: sanitized_url,
        anchor,
        tooltip,
    });
    let change = session.transact_story(story.clone(), ops, TransactionOptions::interactive())?;
    let hyperlink_id = story_part(session.package(), &story).and_then(|part| {
        change
            .created_nodes
            .iter()
            .copied()
            .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.is_wml("hyperlink")))
    });
    Ok((true, json!({ "hyperlinkId": hyperlink_id.map(|id| id.0) })))
}

fn exec_remove_hyperlink(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let story = session.selection().story().clone();
    let hyperlink_id = match opt_node_id(map, "hyperlinkId")? {
        Some(id) => id,
        None => {
            let ordered = session.ordered_selection();
            let part = story_part(session.package(), &story)
                .ok_or_else(|| CommandError::BadRequest("active story missing".to_owned()))?;
            let para = find_element_in_part(part, ordered.start.paragraph_id)
                .ok_or_else(|| CommandError::BadRequest("paragraph missing".to_owned()))?;
            first_child_element_by_name(para, "hyperlink")
                .ok_or_else(|| CommandError::BadRequest("no hyperlink at caret".to_owned()))?
        }
    };
    session.transact_story(
        story,
        [TreeDocOp::RemoveHyperlink { hyperlink_id }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_insert_bookmark(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let name = req_str(map, "name")?.to_owned();
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let start = opt_usize(map, "start")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    let end = opt_usize(map, "end")?.unwrap_or(
        if ordered.start.paragraph_id == ordered.end.paragraph_id {
            u32_to_usize(ordered.end.utf16_offset)
        } else {
            start
        },
    );
    session.transact_story(
        story,
        [TreeDocOp::InsertBookmark {
            paragraph_id,
            start,
            end,
            name,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_delete_bookmark(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let name = req_str(map, "name")?.to_owned();
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::DeleteBookmark { name }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_insert_page_field(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let placeholder = opt_str(map, "placeholder")?.map(ToOwned::to_owned);
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = ordered.start.paragraph_id;
    let offset = u32_to_usize(ordered.start.utf16_offset);
    let op = match opt_str(map, "kind")?.unwrap_or("page") {
        "page" | "PAGE" => TreeDocOp::InsertPageField {
            paragraph_id,
            offset,
            kind: PageFieldKind::Page,
            placeholder,
        },
        "numPages" | "NUMPAGES" => TreeDocOp::InsertPageField {
            paragraph_id,
            offset,
            kind: PageFieldKind::NumPages,
            placeholder,
        },
        "sectionPages" | "SECTIONPAGES" => TreeDocOp::InsertPageField {
            paragraph_id,
            offset,
            kind: PageFieldKind::SectionPages,
            placeholder,
        },
        "date" | "DATE" => TreeDocOp::InsertComplexField {
            paragraph_id,
            offset,
            instruction: "DATE".to_owned(),
            result: Some(placeholder.unwrap_or_else(|| "2026-01-01".to_owned())),
        },
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported page field kind `{other}`"
            )));
        }
    };
    session.transact_story(story, [op], TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

fn parse_equation_input_params(
    map: &serde_json::Map<String, Value>,
    cmd_name: &str,
) -> Result<EquationInput, CommandError> {
    let latex = opt_str(map, "latex")?;
    let omml_xml = opt_str(map, "ommlXml")?;
    let linear_text = opt_str(map, "linearText")?;
    let display = opt_bool(map, "display")?.unwrap_or(false);
    match (latex, omml_xml, linear_text) {
        (Some(src), None, None) => Ok(EquationInput::Latex {
            source: src.to_owned(),
            display,
        }),
        (None, Some(xml), None) => Ok(EquationInput::OmmlXml(xml.to_owned())),
        (None, None, Some(txt)) => Ok(EquationInput::Linear {
            text: txt.to_owned(),
            display,
        }),
        (None, None, None) => Err(CommandError::BadRequest(format!(
            "{cmd_name} requires `latex`, `linearText`, or `ommlXml`"
        ))),
        _ => Err(CommandError::BadRequest(format!(
            "{cmd_name} accepts only one of `latex`, `linearText`, or `ommlXml`"
        ))),
    }
}

fn find_first_equation_in_elem(elem: &OoxmlElement) -> Option<NodeId> {
    if elem.namespace == XmlNamespace::Omml
        && matches!(elem.local_name.as_ref(), "oMathPara" | "oMath")
    {
        return Some(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_first_equation_in_elem(ce)
        {
            return Some(found);
        }
    }
    None
}

fn resolve_target_equation_id(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<NodeId, CommandError> {
    if let Some(id) = opt_node_id(map, "equationId")? {
        return Ok(id);
    }
    let part = story_part(session.package(), session.selection().story()).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let para = find_element_in_part(part, session.ordered_selection().start.paragraph_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    find_first_equation_in_elem(para)
        .ok_or_else(|| CommandError::BadRequest("missing `equationId`".to_owned()))
}

fn read_equation_summary_json(
    session: &EditorSession,
    equation_id: NodeId,
) -> Result<Value, CommandError> {
    let part = story_part(session.package(), session.selection().story()).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let eq = find_element_in_part(part, equation_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    if eq.namespace != XmlNamespace::Omml
        || !matches!(eq.local_name.as_ref(), "oMath" | "oMathPara")
    {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "target node is not an OMML equation".to_owned(),
        )));
    }
    let display = eq.local_name.as_ref() == "oMathPara";
    let latex = omml_to_latex(eq);
    let omml_xml = serialize_ooxml_element(eq)
        .map_err(|e| CommandError::Rejected(StoreRejection::InvalidOperation(e.to_string())))?;
    Ok(json!({
        "equationId": equation_id.0,
        "display": display,
        "latex": latex,
        "ommlXml": omml_xml,
    }))
}

fn exec_insert_equation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "latex",
            "display",
            "ommlXml",
            "linearText",
            "paragraphId",
            "offset",
        ],
    )?;
    let equation = parse_equation_input_params(map, "insert.equation")?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertEquation {
            paragraph_id,
            offset,
            equation,
        }],
        TransactionOptions::interactive(),
    )?;
    let eq_id = story_part(session.package(), &story).and_then(|part| {
        change.created_nodes.iter().copied().find(|&id| {
            find_element_in_part(part, id)
                .is_some_and(|e| matches!(e.local_name.as_ref(), "oMath" | "oMathPara"))
        })
    });
    Ok((true, json!({ "equationId": eq_id.map(|id| id.0) })))
}

fn exec_equation_update(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["equationId", "latex", "display", "ommlXml", "linearText"],
    )?;
    let equation_id = resolve_target_equation_id(session, map)?;
    let equation = parse_equation_input_params(map, "equation.update")?;
    let story = session.selection().story().clone();
    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::UpdateEquation {
            equation_id,
            equation,
        }],
        TransactionOptions::interactive(),
    )?;
    let surviving_id = story_part(session.package(), &story)
        .and_then(|part| {
            if find_element_in_part(part, equation_id).is_some() {
                Some(equation_id)
            } else {
                change.dirty_nodes.iter().copied().rev().find(|&id| {
                    find_element_in_part(part, id).is_some_and(|e| {
                        e.namespace == XmlNamespace::Omml
                            && matches!(e.local_name.as_ref(), "oMath" | "oMathPara")
                    })
                })
            }
        })
        .unwrap_or(equation_id);
    Ok((true, read_equation_summary_json(session, surviving_id)?))
}

fn exec_equation_inspect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["equationId"])?;
    let equation_id = resolve_target_equation_id(session, map)?;
    Ok((false, read_equation_summary_json(session, equation_id)?))
}

fn exec_remove_equation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let equation_id = opt_node_id(map, "equationId")?
        .ok_or_else(|| CommandError::BadRequest("missing `equationId`".to_owned()))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::RemoveEquation { equation_id }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_insert_toc(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    if !matches!(session.selection().story(), StoryScope::Body) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.bodyOnlyToc"),
        )));
    }
    let anchor_block_id = opt_node_id(map, "anchorBlockId")?
        .unwrap_or(session.ordered_selection().start.paragraph_id);
    let insert_after = opt_bool(map, "insertAfter")?.unwrap_or(true);
    let heading_max_level = u8::try_from(opt_u64(map, "headingMaxLevel")?.unwrap_or(3))
        .map_err(|_| CommandError::BadRequest("invalid headingMaxLevel".to_owned()))?;
    let entries = parse_toc_entries(map.get("entries"))?;
    let change = session.transact_story(
        StoryScope::Body,
        [TreeDocOp::InsertToc {
            anchor_block_id,
            insert_after,
            heading_max_level,
            entries,
        }],
        TransactionOptions::interactive(),
    )?;
    let toc_id = change.created_nodes.iter().copied().find(|&id| {
        find_element_in_part(session.package().main_part(), id).is_some_and(|e| e.is_wml("sdt"))
    });
    Ok((true, json!({ "tocId": toc_id.map(|id| id.0) })))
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

fn inline_unit_len(elem: &OoxmlElement) -> usize {
    match elem.kind {
        NodeKind::Text => elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_text)
            .map(|t| t.value.encode_utf16().count())
            .sum(),
        _ if elem.is_wml("tab")
            || elem.is_wml("br")
            || elem.is_wml("cr")
            || elem.is_wml("noBreakHyphen")
            || elem.is_wml("softHyphen")
            || elem.is_wml("sym")
            || elem.is_wml("footnoteReference")
            || elem.is_wml("endnoteReference")
            || elem.is_wml("drawing")
            || elem.is_wml("object")
            || elem.is_wml("pict")
            || elem.local_name.as_ref() == "oMath" =>
        {
            1
        }
        _ if elem.is_wml("del")
            || elem.is_wml("moveFrom")
            || matches!(
                elem.kind,
                NodeKind::DeletedText
                    | NodeKind::ParagraphProperties
                    | NodeKind::BookmarkStart
                    | NodeKind::BookmarkEnd
                    | NodeKind::FldChar
                    | NodeKind::InstrText
            ) =>
        {
            0
        }
        _ => elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .map(|c| inline_unit_len(c))
            .sum(),
    }
}

fn paragraph_bookmark_utf16_limit(para: &OoxmlElement) -> usize {
    para.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .filter(|e| e.kind != NodeKind::ParagraphProperties)
        .map(|c| inline_unit_len(c))
        .sum()
}

fn caption_label_seq_end_utf16(para: &OoxmlElement) -> Option<(usize, String)> {
    let mut cursor = 0usize;
    let mut label_text = String::new();
    let mut seq_depth = 0usize;
    let mut in_seq_complex = false;

    for child in &para.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if matches!(
            ce.kind,
            NodeKind::ParagraphProperties | NodeKind::BookmarkStart | NodeKind::BookmarkEnd
        ) {
            continue;
        }
        let len = inline_unit_len(ce);
        cursor += len;
        label_text.push_str(&project_final_paragraph_text_nodes(&ce.children));
        if ce.kind == NodeKind::FldSimple && instr_starts_with_ci(ce.wml_attr("instr"), "SEQ") {
            return Some((cursor, label_text));
        }
        if step_complex_seq_child(ce, &mut seq_depth, &mut in_seq_complex) {
            return Some((cursor, label_text));
        }
    }
    None
}

fn instr_starts_with_ci(instr: Option<&str>, prefix: &str) -> bool {
    instr.is_some_and(|s| s.trim_start().to_ascii_uppercase().starts_with(prefix))
}

fn step_complex_seq_child(
    run: &OoxmlElement,
    seq_depth: &mut usize,
    in_seq_complex: &mut bool,
) -> bool {
    for sub in &run.children {
        let Some(se) = sub.as_element() else {
            continue;
        };
        if se.kind == NodeKind::InstrText
            && se
                .children
                .iter()
                .filter_map(OoxmlNode::as_text)
                .any(|t| instr_starts_with_ci(Some(&t.value), "SEQ"))
        {
            *in_seq_complex = true;
        }
        if se.kind == NodeKind::FldChar {
            match se.wml_attr("fldCharType") {
                Some("begin") => *seq_depth += 1,
                Some("end") => {
                    *seq_depth = seq_depth.saturating_sub(1);
                    if *in_seq_complex && *seq_depth == 0 {
                        return true;
                    }
                }
                _ => {}
            }
        }
    }
    false
}

fn project_final_paragraph_text_nodes(nodes: &[OoxmlNode]) -> String {
    let mut out = String::new();
    for node in nodes {
        let Some(el) = node.as_element() else {
            continue;
        };
        if el.is_wml("del")
            || el.is_wml("moveFrom")
            || matches!(
                el.kind,
                NodeKind::DeletedText | NodeKind::ParagraphProperties
            )
        {
            continue;
        }
        if el.kind == NodeKind::Text {
            for ch in &el.children {
                if let Some(t) = ch.as_text() {
                    out.push_str(&t.value);
                }
            }
        } else {
            out.push_str(&project_final_paragraph_text_nodes(&el.children));
        }
    }
    out
}

fn find_note_ref_in_body(
    part: &OoxmlPart,
    body_idx: &PartIndex,
    is_footnote: bool,
    target_note_id: Option<i32>,
    target_para_id: Option<NodeId>,
) -> Option<(NodeId, usize, usize)> {
    let elem_name = if is_footnote {
        "footnoteReference"
    } else {
        "endnoteReference"
    };
    let mut ordinal = 0usize;
    for &pid in body_idx.paragraphs() {
        let Some(para) = find_element_in_part(part, pid) else {
            continue;
        };
        let mut cursor = 0usize;
        for ch in &para.children {
            let Some(ce) = ch.as_element() else {
                continue;
            };
            if ce.kind == NodeKind::ParagraphProperties {
                continue;
            }
            let len = inline_unit_len(ce);
            if let Some(found) = scan_run_for_note_ref(ce, elem_name) {
                ordinal += 1;
                let id_matches = target_note_id.is_none_or(|nid| nid == found);
                let para_matches = target_para_id.is_none_or(|p| p == pid);
                if id_matches && para_matches {
                    return Some((pid, cursor, ordinal));
                }
            }
            cursor += len;
        }
    }
    None
}

fn scan_run_for_note_ref(elem: &OoxmlElement, elem_name: &str) -> Option<i32> {
    if elem.is_wml(elem_name) {
        return elem
            .wml_attr("id")
            .and_then(|s| s.trim().parse::<i32>().ok());
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element()
            && let Some(id) = scan_run_for_note_ref(ce, elem_name)
        {
            return Some(id);
        }
    }
    None
}

fn find_existing_para_bookmark(
    para: &OoxmlElement,
    req_start: usize,
    req_end: usize,
) -> Option<String> {
    let mut cursor = 0usize;
    let mut open: BTreeMap<String, (String, usize)> = BTreeMap::new();
    for ch in &para.children {
        let Some(ce) = ch.as_element() else {
            continue;
        };
        if ce.kind == NodeKind::ParagraphProperties {
            continue;
        }
        if ce.kind == NodeKind::BookmarkStart {
            if let (Some(id), Some(name)) = (ce.wml_attr("id"), ce.wml_attr("name")) {
                open.insert(id.to_owned(), (name.to_owned(), cursor));
            }
            continue;
        }
        if ce.kind == NodeKind::BookmarkEnd {
            if let Some(id) = ce.wml_attr("id")
                && let Some((name, start)) = open.remove(id)
                && start == req_start
                && cursor == req_end
            {
                return Some(name);
            }
            continue;
        }
        cursor += inline_unit_len(ce);
    }
    None
}

fn allocate_deterministic_ref_bookmark(index: &PartIndex, prefix: &str, seed: u64) -> String {
    let base = format!("{prefix}{seed}");
    if index.bookmark(&base).is_none() {
        return base;
    }
    for suffix in 1..10_000usize {
        let candidate = format!("{base}_{suffix}");
        if index.bookmark(&candidate).is_none() {
            return candidate;
        }
    }
    format!("{base}_overflow")
}

struct XrefTargetSpec {
    bookmark: String,
    create_bm: Option<TreeDocOp>,
    instruction: String,
    placeholder: String,
}

fn resolve_bookmark_xref_target(
    session: &mut EditorSession,
    insert_as: &str,
    h_flag: &str,
    map: &serde_json::Map<String, Value>,
) -> Result<XrefTargetSpec, CommandError> {
    let insert_para_id = session.ordered_selection().start.paragraph_id;
    let layout = session.ensure_print_layout_arc()?;
    let body_idx = session.store().body().index();
    let bm = req_str(map, "bookmark")?.to_owned();
    if body_idx.bookmark(&bm).is_none() {
        return Err(CommandError::BadRequest(format!(
            "bookmark `{bm}` not found"
        )));
    }
    let info = layout.bookmarks.get(&bm);
    let placeholder = match insert_as {
        "pageNumber" => info.map_or_else(|| "1".to_owned(), |b| b.display_page_number.clone()),
        "aboveBelow" => info
            .map(|b| relative_pos_label(body_idx.paragraphs(), b.paragraph_id, insert_para_id))
            .unwrap_or_else(|| "below".to_owned()),
        _ => info.map_or_else(|| bm.clone(), |b| b.text.clone()),
    };
    let instruction = match insert_as {
        "pageNumber" => format!("PAGEREF {bm}{h_flag}"),
        "aboveBelow" => format!("REF {bm} \\p{h_flag}"),
        _ => format!("REF {bm}{h_flag}"),
    };
    Ok(XrefTargetSpec {
        bookmark: bm,
        create_bm: None,
        instruction,
        placeholder,
    })
}

fn resolve_target_para_and_span(
    session: &EditorSession,
    target_kind: &str,
    insert_as: &str,
    map: &serde_json::Map<String, Value>,
) -> Result<(NodeId, usize, usize, String, &'static str), CommandError> {
    let main_part = session.package().main_part();
    let body_idx = session.store().body().index();
    if matches!(target_kind, "footnote" | "endnote") {
        let (pid, pos, ord) = find_note_ref_in_body(
            main_part,
            body_idx,
            target_kind == "footnote",
            opt_i32(map, "noteId")?,
            opt_node_id(map, "paragraphId")?,
        )
        .ok_or_else(|| CommandError::BadRequest(format!("{target_kind} target not found")))?;
        let lim =
            find_element_in_part(main_part, pid).map_or(pos + 1, paragraph_bookmark_utf16_limit);
        return Ok((
            pid,
            pos.min(lim),
            (pos + 1).min(lim),
            ord.to_string(),
            "_RefNote",
        ));
    }
    if !matches!(target_kind, "heading" | "caption" | "numberedItem") {
        return Err(CommandError::BadRequest(format!(
            "unsupported cross-reference targetKind `{target_kind}`"
        )));
    }
    let pid = resolve_target_paragraph_id(body_idx, map)?;
    let para = find_element_in_part(main_part, pid)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    if target_kind == "caption" && insert_as == "labelAndNumber" {
        let (seq_end, lbl_text) = caption_label_seq_end_utf16(para).unwrap_or_else(|| {
            (
                paragraph_bookmark_utf16_limit(para),
                project_final_paragraph_text(para),
            )
        });
        return Ok((pid, 0, seq_end, lbl_text.trim().to_owned(), "_RefLbl"));
    }
    let end = paragraph_bookmark_utf16_limit(para);
    let txt = project_final_paragraph_text(para).trim().to_owned();
    Ok((pid, 0, end, txt, "_Ref"))
}

fn resolve_target_paragraph_id(
    body_idx: &PartIndex,
    map: &serde_json::Map<String, Value>,
) -> Result<NodeId, CommandError> {
    if let Some(p) = opt_node_id(map, "paragraphId")? {
        return Ok(p);
    }
    if let Some(bm) = opt_str(map, "bookmark")? {
        return body_idx
            .bookmark(bm)
            .ok_or_else(|| CommandError::BadRequest(format!("bookmark `{bm}` not found")));
    }
    Err(CommandError::BadRequest(
        "missing target `paragraphId`".to_owned(),
    ))
}

fn resolve_xref_target(
    session: &mut EditorSession,
    target_kind: &str,
    insert_as: &str,
    hyperlink: bool,
    map: &serde_json::Map<String, Value>,
) -> Result<XrefTargetSpec, CommandError> {
    let h_flag = if hyperlink { " \\h" } else { "" };
    if target_kind == "bookmark" {
        return resolve_bookmark_xref_target(session, insert_as, h_flag, map);
    }
    let (target_pid, bm_start, bm_end, default_text, prefix) =
        resolve_target_para_and_span(session, target_kind, insert_as, map)?;
    let insert_para_id = session.ordered_selection().start.paragraph_id;
    let layout = session.ensure_print_layout_arc()?;
    let main_part = session.package().main_part();
    let body_idx = session.store().body().index();
    let target_para = find_element_in_part(main_part, target_pid)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;

    let (bm_name, create_bm) =
        if let Some(existing) = find_existing_para_bookmark(target_para, bm_start, bm_end) {
            (existing, None)
        } else {
            check_target_node_editable(session, &StoryScope::Body, target_pid)?;
            let fresh = allocate_deterministic_ref_bookmark(body_idx, prefix, target_pid.0);
            let op = TreeDocOp::InsertBookmark {
                paragraph_id: target_pid,
                start: bm_start,
                end: bm_end,
                name: fresh.clone(),
            };
            (fresh, Some(op))
        };

    let instruction = match insert_as {
        "pageNumber" => format!("PAGEREF {bm_name}{h_flag}"),
        "aboveBelow" => format!("REF {bm_name} \\p{h_flag}"),
        "noteNumber" if matches!(target_kind, "footnote" | "endnote") => {
            format!("NOTEREF {bm_name}{h_flag}")
        }
        _ => format!("REF {bm_name}{h_flag}"),
    };
    let page_num = lookup_target_page_number(&layout, &bm_name, target_pid);
    let placeholder = match insert_as {
        "pageNumber" => page_num,
        "aboveBelow" => relative_pos_label(body_idx.paragraphs(), target_pid, insert_para_id),
        _ => default_text,
    };

    Ok(XrefTargetSpec {
        bookmark: bm_name,
        create_bm,
        instruction,
        placeholder,
    })
}

fn lookup_target_page_number(layout: &DocumentLayout, bm_name: &str, target_pid: NodeId) -> String {
    layout
        .bookmarks
        .get(bm_name)
        .map(|b| b.display_page_number.clone())
        .or_else(|| {
            layout
                .caption_entries
                .iter()
                .find(|c| c.paragraph_id == target_pid)
                .map(|c| c.page_number.clone())
        })
        .unwrap_or_else(|| "1".to_owned())
}

fn relative_pos_label(paragraphs: &[NodeId], target_pid: NodeId, current_pid: NodeId) -> String {
    let t_idx = paragraphs.iter().position(|&id| id == target_pid);
    let c_idx = paragraphs.iter().position(|&id| id == current_pid);
    match (t_idx, c_idx) {
        (Some(t), Some(c)) if t < c => "above".to_owned(),
        _ => "below".to_owned(),
    }
}

fn exec_insert_cross_reference(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "targetKind",
            "insertAs",
            "hyperlink",
            "bookmark",
            "paragraphId",
            "noteId",
            "offset",
        ],
    )?;
    ensure_selection_editable(session)?;

    let target_kind = opt_str(map, "targetKind")?.unwrap_or_else(|| {
        if map.contains_key("bookmark") && !map.contains_key("paragraphId") {
            "bookmark"
        } else {
            "heading"
        }
    });
    let insert_as = match opt_str(map, "insertAs")? {
        None => {
            if matches!(target_kind, "footnote" | "endnote") {
                "noteNumber"
            } else {
                "text"
            }
        }
        Some(v @ ("text" | "pageNumber" | "labelAndNumber" | "aboveBelow" | "noteNumber")) => v,
        Some(other) => {
            return Err(CommandError::BadRequest(format!(
                "unsupported `insertAs` mode `{other}`"
            )));
        }
    };
    let hyperlink = opt_bool(map, "hyperlink")?.unwrap_or(true);
    let resolved = resolve_xref_target(session, target_kind, insert_as, hyperlink, map)?;

    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let insert_pid = ordered.start.paragraph_id;
    let insert_offset =
        opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    let insert_field_op = TreeDocOp::InsertComplexField {
        paragraph_id: insert_pid,
        offset: insert_offset,
        instruction: resolved.instruction.clone(),
        result: Some(resolved.placeholder.clone()),
    };

    let bm_created = resolved.create_bm.is_some();
    if let Some(bm_op) = resolved.create_bm {
        if matches!(story, StoryScope::Body) {
            session.transact_story(
                StoryScope::Body,
                [bm_op, insert_field_op],
                TransactionOptions::interactive(),
            )?;
        } else {
            let sel_before = session.final_selection_mark();
            session.with_atomic_package_undo(story.clone(), Some(sel_before), |store| {
                store.transact_story(
                    StoryScope::Body,
                    [bm_op],
                    TransactionOptions::with_history(false),
                )?;
                store.transact_story(
                    story,
                    [insert_field_op],
                    TransactionOptions::with_history(false),
                )?;
                Ok(((), Some(sel_before)))
            })?;
        }
    } else {
        session.transact_story(story, [insert_field_op], TransactionOptions::interactive())?;
    }

    Ok((
        true,
        json!({
            "bookmark": resolved.bookmark,
            "instruction": resolved.instruction,
            "placeholder": resolved.placeholder,
            "bookmarkCreated": bm_created,
        }),
    ))
}

pub const MAX_CONCORDANCE_BYTES: usize = 1_048_576;
pub const MAX_CONCORDANCE_ENTRIES: usize = 2_000;

fn slice_utf16_range(text: &str, start_u16: usize, end_u16: usize) -> String {
    if start_u16 >= end_u16 {
        return String::new();
    }
    let mut out = String::new();
    let mut pos = 0usize;
    for ch in text.chars() {
        let next = pos + ch.len_utf16();
        if next > start_u16 && pos < end_u16 {
            out.push(ch);
        }
        pos = next;
        if pos >= end_u16 {
            break;
        }
    }
    out
}

fn selected_plain_text_for_index(session: &EditorSession) -> String {
    if session.selection().is_collapsed() {
        return String::new();
    }
    let ordered = session.ordered_selection();
    let Some(part) = story_part(session.package(), session.selection().story()) else {
        return String::new();
    };
    let Some(para) = find_element_in_part(part, ordered.start.paragraph_id) else {
        return String::new();
    };
    let full = project_final_paragraph_text(para);
    let start = u32_to_usize(ordered.start.utf16_offset);
    let end = if ordered.start.paragraph_id == ordered.end.paragraph_id {
        u32_to_usize(ordered.end.utf16_offset)
    } else {
        full.encode_utf16().count()
    };
    slice_utf16_range(&full, start, end).trim().to_owned()
}

fn exec_insert_mark_tc_entry(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["paragraphId", "offset", "text", "level", "identifier"],
    )?;
    ensure_selection_editable(session)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    check_target_node_editable(session, &story, paragraph_id)?;
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    let text = if let Some(t) = opt_str(map, "text")? {
        t.to_owned()
    } else {
        let sel = selected_plain_text_for_index(session);
        if sel.is_empty() {
            return Err(CommandError::BadRequest(
                "insert.markTcEntry requires `text` or non-empty selection".to_owned(),
            ));
        }
        sel
    };
    let lvl_u64 = opt_u64(map, "level")?.unwrap_or(1);
    let level = u8::try_from(lvl_u64)
        .ok()
        .filter(|v| (1..=9).contains(v))
        .ok_or_else(|| CommandError::BadRequest("TC `level` must be in 1..=9".to_owned()))?;
    let identifier = opt_str(map, "identifier")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    session.transact_story(
        story,
        [TreeDocOp::InsertTcEntry {
            paragraph_id,
            offset,
            text: text.clone(),
            level,
            identifier,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((
        true,
        json!({ "paragraphId": paragraph_id.0, "text": text, "level": level }),
    ))
}

fn exec_insert_mark_index_entry(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "paragraphId",
            "offset",
            "mainEntry",
            "subEntry",
            "crossRef",
            "rangeBookmark",
            "bold",
            "italic",
            "markAll",
        ],
    )?;
    ensure_selection_editable(session)?;

    let selected = selected_plain_text_for_index(session);
    let main_entry = opt_str(map, "mainEntry")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| selected.clone());
    if main_entry.is_empty() {
        return Err(CommandError::BadRequest(
            "insert.markIndexEntry requires `mainEntry` or non-empty selection".to_owned(),
        ));
    }
    let spec = IndexEntrySpec {
        main_entry,
        sub_entry: opt_str(map, "subEntry")?
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        cross_ref: opt_str(map, "crossRef")?
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        range_bookmark: opt_str(map, "rangeBookmark")?
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        bold: opt_bool(map, "bold")?.unwrap_or(false),
        italic: opt_bool(map, "italic")?.unwrap_or(false),
    };
    let mark_all = opt_bool(map, "markAll")?.unwrap_or(false);

    if !mark_all {
        let story = session.selection().story().clone();
        let ordered = session.ordered_selection();
        let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
        check_target_node_editable(session, &story, paragraph_id)?;
        let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.end.utf16_offset));
        session.transact_story(
            story,
            [TreeDocOp::InsertXeEntry {
                paragraph_id,
                offset,
                spec: spec.clone(),
            }],
            TransactionOptions::interactive(),
        )?;
        return Ok((
            true,
            json!({ "markedCount": 1, "mainEntry": spec.main_entry }),
        ));
    }

    let search_term = if !selected.is_empty() {
        selected
    } else {
        spec.main_entry.clone()
    };
    let rules = vec![ConcordanceRule {
        search_term,
        spec: spec.clone(),
    }];
    let ops = collect_body_xe_ops_for_rules(session.package().main_part(), &rules);
    let marked_count = ops.len();
    if marked_count > 0 {
        session.transact_story(StoryScope::Body, ops, TransactionOptions::interactive())?;
    }
    Ok((
        marked_count > 0,
        json!({ "markedCount": marked_count, "mainEntry": spec.main_entry }),
    ))
}

fn parse_compiled_index_paragraphs(
    raw: Option<&Value>,
) -> Result<Vec<CompiledIndexParagraph>, CommandError> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`paragraphs` must be an array".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item.as_object().ok_or_else(|| {
            CommandError::BadRequest("index paragraph entry must be an object".to_owned())
        })?;
        let text = obj
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| CommandError::BadRequest("index paragraph missing `text`".to_owned()))?
            .to_owned();
        let style_id = obj
            .get("styleId")
            .and_then(Value::as_str)
            .unwrap_or("Index1")
            .to_owned();
        let is_heading = obj
            .get("isHeading")
            .and_then(Value::as_bool)
            .unwrap_or(style_id == "IndexHeading");
        out.push(CompiledIndexParagraph {
            text,
            style_id,
            is_heading,
        });
    }
    Ok(out)
}

fn exec_insert_index(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "insertAfterParagraphId",
            "columns",
            "headingLetter",
            "runIn",
            "entryType",
            "separator",
            "paragraphs",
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

    let cols_u64 = opt_u64(map, "columns")?.unwrap_or(2);
    let columns = u8::try_from(cols_u64)
        .ok()
        .filter(|c| (1..=4).contains(c))
        .ok_or_else(|| CommandError::BadRequest("index `columns` must be in 1..=4".to_owned()))?;
    let heading_letter = opt_bool(map, "headingLetter")?.unwrap_or(true);
    let run_in = opt_bool(map, "runIn")?.unwrap_or(false);
    let entry_type = opt_str(map, "entryType")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let separator = opt_str(map, "separator")?.unwrap_or(", ").to_owned();

    let paragraphs = if map.get("paragraphs").is_some() {
        parse_compiled_index_paragraphs(map.get("paragraphs"))?
    } else {
        let layout = session.ensure_print_layout_arc()?;
        let spec = IndexSpec {
            columns,
            heading_template: heading_letter.then(|| "A".to_owned()),
            separator: separator.clone(),
            run_in,
            entry_type: entry_type.clone(),
        };
        let groups =
            build_alphabetical_index_entries(&layout.index_entries, &spec, &layout.bookmarks);
        format_index_paragraphs(&groups, &spec)
    };

    let change = session.transact_story(
        StoryScope::Body,
        [TreeDocOp::InsertIndex {
            insert_after_paragraph_id,
            columns,
            heading_letter,
            run_in,
            entry_type,
            separator: (separator != ", ").then_some(separator),
            paragraphs,
        }],
        TransactionOptions::interactive(),
    )?;
    let index_id = change.created_nodes.iter().copied().find(|&id| {
        find_element_in_part(session.package().main_part(), id).is_some_and(|e| e.is_wml("sdt"))
    });
    Ok((true, json!({ "indexId": index_id.map(|id| id.0) })))
}

struct ConcordanceRule {
    search_term: String,
    spec: IndexEntrySpec,
}

fn decode_concordance_level(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(&next) = chars.peek()
            && matches!(next, ':' | '"' | '\\')
        {
            chars.next();
            out.push(next);
            continue;
        }
        out.push(c);
    }
    out
}

fn split_concordance_entry(raw: &str) -> Result<(String, Option<String>), CommandError> {
    let mut split_byte = None;
    let mut escaped = false;
    for (idx, ch) in raw.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == ':' {
            split_byte = Some(idx);
            break;
        }
    }
    let (main_raw, sub_raw) = match split_byte {
        Some(pos) => (&raw[..pos], Some(&raw[pos + 1..])),
        None => (raw, None),
    };
    let main = decode_concordance_level(main_raw).trim().to_owned();
    let sub = sub_raw
        .map(decode_concordance_level)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty());
    if main.is_empty() || !is_xml_safe(&main) || main.contains(['\n', '\r']) {
        return Err(CommandError::BadRequest(
            "concordance entry contains invalid characters or empty main term".to_owned(),
        ));
    }
    if let Some(ref s) = sub
        && (!is_xml_safe(s) || s.contains(['\n', '\r']))
    {
        return Err(CommandError::BadRequest(
            "concordance subentry contains invalid characters".to_owned(),
        ));
    }
    Ok((main, sub))
}

fn parse_concordance_rules(text: &str) -> Result<Vec<ConcordanceRule>, CommandError> {
    let clean = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut rules = Vec::new();
    for (idx, line) in clean.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((raw_term, raw_entry)) = line.split_once('\t') else {
            return Err(CommandError::BadRequest(format!(
                "concordance line {} is missing tab delimiter",
                idx + 1
            )));
        };
        let term = raw_term.trim();
        let entry = raw_entry.trim();
        if term.is_empty() || entry.is_empty() {
            return Err(CommandError::BadRequest(format!(
                "concordance line {} has empty search term or index entry",
                idx + 1
            )));
        }
        if rules.len() >= MAX_CONCORDANCE_ENTRIES {
            return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                format!("concordance rules exceed limit of {MAX_CONCORDANCE_ENTRIES}"),
            )));
        }
        let (main_entry, sub_entry) = split_concordance_entry(entry)?;
        rules.push(ConcordanceRule {
            search_term: term.to_owned(),
            spec: IndexEntrySpec {
                main_entry,
                sub_entry,
                cross_ref: None,
                range_bookmark: None,
                bold: false,
                italic: false,
            },
        });
    }
    Ok(rules)
}

fn is_skipped_body_sdt(sdt: &OoxmlElement) -> bool {
    sdt_has_gallery_in(
        sdt,
        &[
            "Table of Contents",
            "Table of Figures",
            "Index",
            "Bibliography",
            "Bibliographies",
        ],
    ) || extract_sdt_field_instruction_by_kw(sdt, "TOC").is_some()
        || extract_sdt_field_instruction_by_kw(sdt, "INDEX").is_some()
        || extract_sdt_field_instruction_by_kw(sdt, "BIBLIOGRAPHY").is_some()
        || super::sdt_content_is_locked(sdt)
}

fn collect_editable_body_paragraphs<'a>(elem: &'a OoxmlElement, out: &mut Vec<&'a OoxmlElement>) {
    if (elem.kind == NodeKind::ContentControl || elem.is_wml("sdt")) && is_skipped_body_sdt(elem) {
        return;
    }
    if elem.is_wml("del")
        || elem.is_wml("moveFrom")
        || matches!(
            elem.kind,
            NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
        )
    {
        return;
    }
    if elem.kind == NodeKind::Paragraph {
        out.push(elem);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_editable_body_paragraphs(ce, out);
        }
    }
}

fn body_para_in_toc_or_index_span(paras: &[&OoxmlElement]) -> Vec<bool> {
    let mut skip = vec![false; paras.len()];
    let mut stack: Vec<(usize, String, bool)> = Vec::new();
    for (p_idx, para) in paras.iter().enumerate() {
        scan_para_field_spans(para, p_idx, &mut stack, &mut skip);
    }
    skip
}

fn scan_para_field_spans(
    elem: &OoxmlElement,
    p_idx: usize,
    stack: &mut Vec<(usize, String, bool)>,
    skip: &mut [bool],
) {
    if elem.kind == NodeKind::FldChar {
        match elem.wml_attr("fldCharType") {
            Some("begin") => stack.push((p_idx, String::new(), false)),
            Some("separate") => {
                if let Some(top) = stack.last_mut() {
                    top.2 = true;
                }
            }
            Some("end") => {
                if let Some((start_idx, instr, _)) = stack.pop()
                    && matches!(
                        parse_field_instruction(&instr),
                        FieldKind::Toc(_) | FieldKind::Index(_)
                    )
                {
                    for flag in &mut skip[start_idx..=p_idx] {
                        *flag = true;
                    }
                }
            }
            _ => {}
        }
        return;
    }
    if elem.kind == NodeKind::InstrText
        && let Some(top) = stack.last_mut()
        && !top.2
    {
        append_text_children(elem, &mut top.1);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            scan_para_field_spans(ce, p_idx, stack, skip);
        }
    }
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

fn elem_is_run_vanish(run: &OoxmlElement) -> bool {
    run.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::RunProperties || e.is_wml("rPr"))
        .is_some_and(|rpr| {
            rpr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|p| {
                    p.is_wml("vanish") && !matches!(p.wml_attr("val"), Some("0" | "false" | "off"))
                })
        })
}

fn elem_has_rpr_change(run: &OoxmlElement) -> bool {
    run.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::RunProperties || e.is_wml("rPr"))
        .is_some_and(|rpr| {
            rpr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|p| {
                    p.is_wml("rPrChange")
                        || p.is_wml("ins")
                        || p.is_wml("del")
                        || p.kind.is_content_revision_kind()
                })
        })
}

fn is_scan_skipped_elem(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::ParagraphProperties
            | NodeKind::RunProperties
            | NodeKind::RevisionDelete
            | NodeKind::RevisionMoveFrom
            | NodeKind::DeletedText
            | NodeKind::BookmarkStart
            | NodeKind::BookmarkEnd
            | NodeKind::CommentReference
    ) || elem.kind.is_range_marker_kind()
        || (elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "del" | "moveFrom" | "delText" | "delInstrText"
            ))
}

fn is_scan_recursable_container(elem: &OoxmlElement) -> bool {
    matches!(
        elem.kind,
        NodeKind::Run
            | NodeKind::RevisionInsert
            | NodeKind::RevisionMoveTo
            | NodeKind::Hyperlink
            | NodeKind::ContentControl
    ) || elem.is_wml("sdt")
        || (elem.kind == NodeKind::Generic
            && elem.namespace == XmlNamespace::Wml
            && matches!(
                elem.local_name.as_ref(),
                "r" | "ins" | "moveTo" | "smartTag" | "dir" | "bdo" | "customXml"
            ))
}

fn is_scan_protected_container(elem: &OoxmlElement) -> bool {
    let is_run = elem.kind == NodeKind::Run || (elem.kind == NodeKind::Generic && elem.is_wml("r"));
    elem.kind == NodeKind::Hyperlink
        || matches!(
            elem.kind,
            NodeKind::RevisionInsert | NodeKind::RevisionMoveTo
        )
        || (elem.namespace == XmlNamespace::Wml
            && matches!(elem.local_name.as_ref(), "ins" | "moveTo"))
        || (is_run && (elem_is_run_vanish(elem) || elem_has_rpr_change(elem)))
        || ((elem.kind == NodeKind::ContentControl || elem.is_wml("sdt"))
            && super::sdt_content_is_locked(elem))
}

fn scan_body_para_nodes(nodes: &[OoxmlNode], protected: bool, st: &mut BodyParaScan) {
    for node in nodes {
        let Some(ce) = node.as_element() else {
            continue;
        };
        if is_scan_skipped_elem(ce) {
            continue;
        }
        if ce.kind == NodeKind::FldSimple {
            if let Some(ins) = ce.wml_attr("instr") {
                st.record_xe_instr(st.utf16_cursor, ins);
            }
            st.break_chunk = true;
            scan_body_para_nodes(&ce.children, true, st);
            st.break_chunk = true;
            continue;
        }
        if ce.kind == NodeKind::FldChar || (ce.kind == NodeKind::Generic && ce.is_wml("fldChar")) {
            match ce.wml_attr("fldCharType") {
                Some("begin") => {
                    st.field_depth += 1;
                    if st.field_depth == 1 {
                        st.active_xe_start = st.utf16_cursor;
                        st.active_xe_instr.clear();
                        st.in_instr = true;
                    }
                }
                Some("separate") if st.field_depth == 1 => st.in_instr = false,
                Some("end") => {
                    if st.field_depth == 1 {
                        let instr = std::mem::take(&mut st.active_xe_instr);
                        st.record_xe_instr(st.active_xe_start, &instr);
                        st.in_instr = false;
                    }
                    st.field_depth = st.field_depth.saturating_sub(1);
                }
                _ => {}
            }
            st.break_chunk = true;
            continue;
        }
        if ce.kind == NodeKind::InstrText
            || (ce.kind == NodeKind::Generic && ce.is_wml("instrText"))
        {
            if st.field_depth == 1 && st.in_instr {
                append_text_children(ce, &mut st.active_xe_instr);
            }
            continue;
        }
        if ce.kind == NodeKind::Text {
            let mut txt = String::new();
            append_text_children(ce, &mut txt);
            if !protected && st.field_depth == 0 {
                st.push_visible_text(&txt);
            } else {
                st.break_chunk = true;
                st.utf16_cursor += txt.encode_utf16().count();
            }
            continue;
        }
        if is_inline_unit_atom(ce) {
            st.break_chunk = true;
            st.utf16_cursor += 1;
            continue;
        }
        if !is_scan_recursable_container(ce) {
            st.break_chunk = true;
            continue;
        }
        let child_protected = protected || is_scan_protected_container(ce);
        if child_protected {
            st.break_chunk = true;
        }
        let children = if ce.kind == NodeKind::ContentControl || ce.is_wml("sdt") {
            ce.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|c| c.kind == NodeKind::ContentControlContent || c.is_wml("sdtContent"))
                .map_or(&[][..], |c| &c.children)
        } else {
            &ce.children
        };
        scan_body_para_nodes(children, child_protected, st);
        if child_protected {
            st.break_chunk = true;
        }
    }
}

fn collect_para_xe_matches(
    p_idx: usize,
    para: &OoxmlElement,
    rules: &[ConcordanceRule],
    matches: &mut Vec<(usize, NodeId, usize, usize, IndexEntrySpec)>,
) {
    let mut scan = BodyParaScan::new();
    scan_body_para_nodes(&para.children, false, &mut scan);
    let has_revisions = paragraph_has_revision_markup(para);
    let mut seen_here: BTreeSet<(usize, String, Option<String>)> = BTreeSet::new();
    for chunk in &scan.chunks {
        let bounds = crate::search::word_boundaries(&chunk.text);
        for (r_idx, rule) in rules.iter().enumerate() {
            let mut cursor = 0usize;
            while let Some(rel) = chunk.text[cursor..].find(&rule.search_term) {
                let s = cursor + rel;
                let e = s + rule.search_term.len();
                if crate::search::is_boundary(&bounds, s) && crate::search::is_boundary(&bounds, e)
                {
                    let end_u16 = chunk.utf16_start + chunk.byte_to_utf16[e];
                    let key = (
                        end_u16,
                        rule.spec.main_entry.to_lowercase(),
                        rule.spec.sub_entry.as_ref().map(|x| x.to_lowercase()),
                    );
                    let already_marked = scan
                        .existing_xe
                        .get(&end_u16)
                        .is_some_and(|set| set.contains(&(key.1.clone(), key.2.clone())));
                    let touches_revision =
                        has_revisions && paragraph_touches_revision_span(para, end_u16, end_u16);
                    if !already_marked && !touches_revision && seen_here.insert(key) {
                        matches.push((p_idx, para.id, end_u16, r_idx, rule.spec.clone()));
                    }
                    cursor = e;
                } else {
                    cursor = chunk.text[s..]
                        .chars()
                        .next()
                        .map_or(chunk.text.len(), |c| s + c.len_utf8());
                }
            }
        }
    }
}

fn collect_body_xe_ops_for_rules(part: &OoxmlPart, rules: &[ConcordanceRule]) -> Vec<TreeDocOp> {
    if rules.is_empty() {
        return Vec::new();
    }
    let mut body_paras = Vec::new();
    collect_editable_body_paragraphs(&part.root, &mut body_paras);
    let skip_flags = body_para_in_toc_or_index_span(&body_paras);

    let mut matches: Vec<(usize, NodeId, usize, usize, IndexEntrySpec)> = Vec::new();
    for (p_idx, para) in body_paras.into_iter().enumerate() {
        if skip_flags[p_idx] {
            continue;
        }
        collect_para_xe_matches(p_idx, para, rules, &mut matches);
    }

    matches.sort_by_key(|(p_idx, _, offset, r_idx, _)| (*p_idx, Reverse(*offset), *r_idx));
    matches
        .into_iter()
        .map(
            |(_, paragraph_id, offset, _, spec)| TreeDocOp::InsertXeEntry {
                paragraph_id,
                offset,
                spec,
            },
        )
        .collect()
}

fn exec_index_apply_concordance(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["path"])?;
    ensure_selection_editable(session)?;
    let prot = read_document_protection(session.package());
    if prot.enforced
        && matches!(
            prot.edit,
            DocumentProtectionEdit::ReadOnly | DocumentProtectionEdit::Comments
        )
    {
        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
    }

    let raw_path = req_str(map, "path")?;
    if raw_path.trim().is_empty() {
        return Err(CommandError::BadRequest(
            "concordance `path` cannot be empty".to_owned(),
        ));
    }
    let resolved = resolve_read_str(session, raw_path)?;
    let bytes = read_bounded_file(&resolved, MAX_CONCORDANCE_BYTES)?;
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        CommandError::BadRequest("concordance file must be valid UTF-8 text".to_owned())
    })?;
    let rules = parse_concordance_rules(text)?;

    let ops = collect_body_xe_ops_for_rules(session.package().main_part(), &rules);
    let marked_count = ops.len();
    if marked_count > 0 {
        session.transact_story(StoryScope::Body, ops, TransactionOptions::interactive())?;
    }
    Ok((
        marked_count > 0,
        json!({
            "ruleCount": rules.len(),
            "markedCount": marked_count,
        }),
    ))
}

fn table_has_formula_field(tbl: &OoxmlElement) -> bool {
    if tbl.kind == NodeKind::FldSimple
        && tbl
            .wml_attr("instr")
            .is_some_and(|i| i.trim_start().starts_with('='))
    {
        return true;
    }
    if tbl.kind == NodeKind::InstrText
        && tbl
            .children
            .iter()
            .filter_map(OoxmlNode::as_text)
            .any(|t| t.value.trim_start().starts_with('='))
    {
        return true;
    }
    tbl.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| table_has_formula_field(c))
}

fn extract_sdt_field_instruction_by_kw(sdt: &OoxmlElement, kw_upper: &str) -> Option<String> {
    let content = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlContent || e.is_wml("sdtContent"))?;
    let mut stack = vec![content];
    let mut instr_buf = String::new();
    let mut collecting = false;
    while let Some(el) = stack.pop() {
        if el.kind == NodeKind::FldSimple
            && let Some(ins) = el.wml_attr("instr")
            && ins
                .split_whitespace()
                .next()
                .is_some_and(|kw| kw.eq_ignore_ascii_case(kw_upper))
        {
            return Some(ins.to_owned());
        }
        if el.kind == NodeKind::FldChar {
            match el.wml_attr("fldCharType") {
                Some("begin") => collecting = true,
                Some("separate") | Some("end") if collecting && !instr_buf.is_empty() => {
                    if instr_buf
                        .split_whitespace()
                        .next()
                        .is_some_and(|kw| kw.eq_ignore_ascii_case(kw_upper))
                    {
                        return Some(instr_buf);
                    }
                    instr_buf.clear();
                    collecting = false;
                }
                _ => {}
            }
        } else if collecting && el.kind == NodeKind::InstrText {
            for ch in &el.children {
                if let Some(t) = ch.as_text() {
                    instr_buf.push_str(&t.value);
                }
            }
        }
        for ch in el.children.iter().rev() {
            if let Some(ce) = ch.as_element() {
                stack.push(ce);
            }
        }
    }
    None
}

fn extract_sdt_toc_instruction(sdt: &OoxmlElement) -> Option<String> {
    extract_sdt_field_instruction_by_kw(sdt, "TOC")
}

fn sdt_has_gallery_in(sdt: &OoxmlElement, galleries: &[&str]) -> bool {
    let Some(pr) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlProperties || e.is_wml("sdtPr"))
    else {
        return false;
    };
    pr.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .any(|c| {
            c.is_wml("docPartObj")
                && c.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .any(|g| {
                        g.is_wml("docPartGallery")
                            && g.wml_attr("val").is_some_and(|v| galleries.contains(&v))
                    })
        })
}

fn is_index_sdt_elem(sdt: &OoxmlElement) -> bool {
    (sdt.kind == NodeKind::ContentControl || sdt.is_wml("sdt"))
        && (sdt_has_gallery_in(sdt, &["Index"])
            || extract_sdt_field_instruction_by_kw(sdt, "INDEX").is_some())
}

fn current_sdt_index_paragraphs(sdt: &OoxmlElement) -> Vec<(String, String)> {
    let Some(content) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlContent || e.is_wml("sdtContent"))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ch in &content.children {
        let Some(p) = ch.as_element().filter(|e| e.kind == NodeKind::Paragraph) else {
            continue;
        };
        let style_id = p
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::ParagraphProperties || e.is_wml("pPr"))
            .and_then(|ppr| {
                ppr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("pStyle"))
                    .and_then(|c| c.wml_attr("val"))
            })
            .unwrap_or("")
            .to_owned();
        let text = project_final_paragraph_text(p);
        if style_id.is_empty() && text.is_empty() {
            continue;
        }
        out.push((style_id, text));
    }
    out
}

struct PartUpdateTarget<'a> {
    pkg: &'a OoxmlPackage,
    part_id: &'a PartId,
    part: &'a OoxmlPart,
    index: &'a PartIndex,
}

fn collect_index_sdt_ops(
    target: &PartUpdateTarget<'_>,
    layout: &DocumentLayout,
    ops: &mut Vec<TreeDocOp>,
    covered_sdts: &mut BTreeSet<NodeId>,
) {
    let mut stack = vec![&target.part.root];
    while let Some(el) = stack.pop() {
        if is_index_sdt_elem(el) {
            covered_sdts.insert(el.id);
            if is_index_sdt_updatable(target.pkg, target.part_id, target.index, el.id) {
                let instr = extract_sdt_field_instruction_by_kw(el, "INDEX")
                    .unwrap_or_else(|| r#"INDEX \c "2" \h "A""#.to_owned());
                let spec = parse_index_spec(&instr).unwrap_or_default();
                let groups = build_alphabetical_index_entries(
                    &layout.index_entries,
                    &spec,
                    &layout.bookmarks,
                );
                let paragraphs = format_index_paragraphs(&groups, &spec);
                let existing = current_sdt_index_paragraphs(el);
                let same = existing.len() == paragraphs.len()
                    && existing
                        .iter()
                        .zip(&paragraphs)
                        .all(|((es, et), p)| es == &p.style_id && et == &p.text);
                if !same {
                    ops.push(TreeDocOp::ReplaceIndexResult {
                        index_id: el.id,
                        paragraphs,
                    });
                }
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

fn is_bibliography_sdt_elem(sdt: &OoxmlElement) -> bool {
    (sdt.kind == NodeKind::ContentControl || sdt.is_wml("sdt"))
        && (sdt_has_gallery_in(sdt, &["Bibliography", "Bibliographies"])
            || extract_sdt_field_instruction_by_kw(sdt, "BIBLIOGRAPHY").is_some())
}

fn current_sdt_bibliography_entries(sdt: &OoxmlElement) -> Vec<String> {
    let Some(content) = sdt
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.kind == NodeKind::ContentControlContent || e.is_wml("sdtContent"))
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for ch in &content.children {
        let Some(p) = ch.as_element().filter(|e| e.kind == NodeKind::Paragraph) else {
            continue;
        };
        let is_heading = p
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::ParagraphProperties || e.is_wml("pPr"))
            .and_then(|ppr| {
                ppr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|c| c.is_wml("pStyle"))
                    .and_then(|c| c.wml_attr("val"))
            })
            .is_some_and(|val| val == "BibliographyHeading");
        if is_heading {
            continue;
        }
        let text = project_final_paragraph_text(p);
        if !text.is_empty() {
            out.push(text);
        }
    }
    out
}

fn format_bibliography_entries_from_store(
    bib: &BibliographyStore,
    cited_tags: &[String],
) -> Vec<String> {
    let refs: Vec<&BibSource> = bib.sources.values().collect();
    sort_bibliography_sources(&refs, bib.selected_style, cited_tags)
        .into_iter()
        .map(|(ieee_idx, source)| format_bibliography_entry(source, bib.selected_style, ieee_idx))
        .collect()
}

fn collect_bibliography_sdt_ops(
    target: &PartUpdateTarget<'_>,
    bib: &BibliographyStore,
    cited_tags: &[String],
    ops: &mut Vec<TreeDocOp>,
    covered_sdts: &mut BTreeSet<NodeId>,
) {
    let entries = format_bibliography_entries_from_store(bib, cited_tags);
    let mut stack = vec![&target.part.root];
    while let Some(el) = stack.pop() {
        if is_bibliography_sdt_elem(el) {
            covered_sdts.insert(el.id);
            if is_bibliography_sdt_updatable(target.part, target.index, el.id)
                && !is_paragraph_forms_protected(target.pkg, target.part_id, target.index, el.id)
            {
                let existing = current_sdt_bibliography_entries(el);
                if existing != entries {
                    ops.push(TreeDocOp::ReplaceBibliographyResult {
                        bibliography_id: el.id,
                        entries: entries.clone(),
                    });
                }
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

fn format_index_summary(layout: &DocumentLayout) -> Option<String> {
    if layout.index_entries.is_empty() {
        return None;
    }
    let spec = IndexSpec::default();
    let groups = build_alphabetical_index_entries(&layout.index_entries, &spec, &layout.bookmarks);
    let paras = format_index_paragraphs(&groups, &spec);
    if paras.is_empty() {
        return None;
    }
    let parts: Vec<&str> = paras.iter().map(|p| p.text.as_str()).collect();
    Some(parts.join("; "))
}

struct FieldScanEnv<'a> {
    target: &'a PartUpdateTarget<'a>,
    settled_fields: &'a BTreeMap<NodeId, String>,
    index_summary: Option<&'a str>,
    bibliography: &'a BibliographyStore,
    cited_tags: &'a [String],
}

#[derive(Default)]
struct ParaFieldScanner {
    active_begin: Option<NodeId>,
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
        if is_field_updatable(env.target.pkg, env.target.part_id, env.target.index, el.id)
            && let Some(next_val) = resolve_special_or_settled_field(el.id, instr, env)
            && next_val != current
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
                    && is_field_updatable(
                        env.target.pkg,
                        env.target.part_id,
                        env.target.index,
                        begin_id,
                    )
                    && let Some(next_val) =
                        resolve_special_or_settled_field(begin_id, &self.instr_buf, env)
                    && next_val != self.cached_buf
                {
                    ops.push(TreeDocOp::SetFieldResult {
                        field_start_id: begin_id,
                        result: next_val,
                    });
                }
                if self.depth <= 1 {
                    self.in_instr = false;
                    self.in_result = false;
                }
                self.depth = self.depth.saturating_sub(1);
            }
            _ => {}
        }
    }
}

fn append_text_children(el: &OoxmlElement, out: &mut String) {
    for ch in &el.children {
        if let Some(t) = ch.as_text() {
            out.push_str(&t.value);
        }
    }
}

fn collect_part_field_update_ops(
    env: &FieldScanEnv<'_>,
    covered_sdts: &BTreeSet<NodeId>,
    ops: &mut Vec<TreeDocOp>,
) {
    let mut stack = vec![&env.target.part.root];
    while let Some(el) = stack.pop() {
        if (el.kind == NodeKind::ContentControl || el.is_wml("sdt"))
            && covered_sdts.contains(&el.id)
        {
            continue;
        }
        if el.kind == NodeKind::Paragraph {
            let mut scanner = ParaFieldScanner::default();
            scanner.step(el, env, ops);
            continue;
        }
        for ch in el.children.iter().rev() {
            if let Some(ce) = ch.as_element() {
                stack.push(ce);
            }
        }
    }
}

fn resolve_special_or_settled_field(
    field_id: NodeId,
    instr: &str,
    env: &FieldScanEnv<'_>,
) -> Option<String> {
    if let Some(val) = env.settled_fields.get(&field_id) {
        return Some(val.clone());
    }
    let upper = instr.trim_start().to_ascii_uppercase();
    if upper.starts_with("INDEX") {
        return env.index_summary.map(ToOwned::to_owned);
    }
    if upper.starts_with("BIBLIOGRAPHY") && !env.bibliography.sources.is_empty() {
        let entries = format_bibliography_entries_from_store(env.bibliography, env.cited_tags);
        if !entries.is_empty() {
            return Some(entries.join("; "));
        }
    }
    if let FieldKind::Citation {
        tag,
        pages,
        suppress_author,
        suppress_year,
        suppress_title,
    } = parse_field_instruction(instr)
        && let Some(source) = env.bibliography.sources.get(&tag)
    {
        let ieee_index = (env.bibliography.selected_style == CitationStyle::Ieee).then(|| {
            env.cited_tags
                .iter()
                .filter(|t| env.bibliography.sources.contains_key(t.as_str()))
                .position(|t| t == &tag)
                .map_or(1, |idx| idx + 1)
        });
        return Some(format_inline_citation(
            source,
            env.bibliography.selected_style,
            ieee_index,
            pages.as_deref(),
            suppress_author,
            suppress_year,
            suppress_title,
        ));
    }
    None
}

fn story_scope_list_for_update_all(pkg: &OoxmlPackage) -> Vec<StoryScope> {
    let mut scopes = vec![StoryScope::Body];
    let main_id = pkg.main_part_id();
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        let rt = rel.rel_type.as_str();
        if rt == rocx_store::REL_TYPE_HEADER || rt == rocx_store::REL_TYPE_FOOTER {
            scopes.push(StoryScope::HeaderFooter {
                rel_id: rel.id.clone(),
            });
        } else if rt == rocx_store::REL_TYPE_FOOTNOTES {
            scopes.push(StoryScope::NotesPart {
                note_kind: NoteKind::Footnote,
            });
        } else if rt == rocx_store::REL_TYPE_ENDNOTES {
            scopes.push(StoryScope::NotesPart {
                note_kind: NoteKind::Endnote,
            });
        }
    }
    scopes
}

fn exec_fields_update_all(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    ensure_selection_editable(session)?;

    let (any_changed, updated_count) = refresh_all_fields_in_session(session)?;
    Ok((
        any_changed,
        json!({
            "updatedCount": updated_count,
        }),
    ))
}

fn collect_body_field_ops(
    target: &PartUpdateTarget<'_>,
    layout: &DocumentLayout,
    bibliography: &BibliographyStore,
    ops: &mut Vec<TreeDocOp>,
    covered_sdts: &mut BTreeSet<NodeId>,
) {
    for &tbl_id in target.index.tables() {
        if let Some(tbl) = find_element_in_part(target.part, tbl_id)
            && table_has_formula_field(tbl)
            && is_table_formula_updatable(target.pkg, target.part_id, target.index, tbl_id)
        {
            ops.push(TreeDocOp::RefreshTableFormulas { table_id: tbl_id });
        }
    }
    collect_toc_sdt_ops(target, layout, ops, covered_sdts);
    collect_index_sdt_ops(target, layout, ops, covered_sdts);
    collect_bibliography_sdt_ops(target, bibliography, &layout.cited_tags, ops, covered_sdts);
}

fn commit_per_story_field_ops(
    session: &mut EditorSession,
    per_story_ops: Vec<(StoryScope, Vec<TreeDocOp>)>,
) -> Result<(bool, usize), CommandError> {
    if per_story_ops.is_empty() {
        return Ok((false, 0));
    }
    if per_story_ops.len() == 1 {
        if let Some((scope, ops)) = per_story_ops.into_iter().next() {
            let count = ops.len();
            let change = session.transact_story(scope, ops, TransactionOptions::interactive())?;
            let changed =
                change.from_revision != change.to_revision || !change.touched_parts.is_empty();
            return Ok((changed, count));
        }
        return Ok((false, 0));
    }
    let active_story = session.selection().story().clone();
    let sel_before = session.final_selection_mark();
    session.with_atomic_package_undo(active_story, Some(sel_before), |store| {
        let mut updated_count = 0usize;
        let mut any_changed = false;
        for (scope, ops) in per_story_ops {
            updated_count += ops.len();
            let change =
                store.transact_story(scope, ops, TransactionOptions::with_history(false))?;
            if change.from_revision != change.to_revision || !change.touched_parts.is_empty() {
                any_changed = true;
            }
        }
        Ok(((any_changed, updated_count), Some(sel_before)))
    })
}

fn refresh_all_fields_in_session(
    session: &mut EditorSession,
) -> Result<(bool, usize), CommandError> {
    let (layout, settled_fields) = session.collect_settled_field_values()?;
    let index_summary = format_index_summary(&layout);
    let bibliography = read_bibliography_from_package(session.package());
    let pkg = session.package();

    let mut per_story_ops: Vec<(StoryScope, Vec<TreeDocOp>)> = Vec::new();
    let scopes = story_scope_list_for_update_all(pkg);

    for scope in scopes {
        let Some((part_id, part)) = story_part_and_id(pkg, &scope) else {
            continue;
        };
        let owned_idx;
        let index = if matches!(scope, StoryScope::Body) {
            session.store().body().index()
        } else if let Some(open_story) = session.store().open_story(&scope) {
            open_story.index()
        } else {
            owned_idx = PartIndex::build(part);
            &owned_idx
        };
        let target = PartUpdateTarget {
            pkg,
            part_id: &part_id,
            part,
            index,
        };
        let mut ops = Vec::new();
        let mut covered_sdts = BTreeSet::new();
        if matches!(scope, StoryScope::Body) {
            collect_body_field_ops(&target, &layout, &bibliography, &mut ops, &mut covered_sdts);
        }
        let env = FieldScanEnv {
            target: &target,
            settled_fields: &settled_fields,
            index_summary: index_summary.as_deref(),
            bibliography: &bibliography,
            cited_tags: &layout.cited_tags,
        };
        collect_part_field_update_ops(&env, &covered_sdts, &mut ops);
        if matches!(scope, StoryScope::Body) && session.is_master_expanded() {
            ops.retain(|op| {
                let target_id = match op {
                    TreeDocOp::SetFieldResult { field_start_id, .. } => Some(*field_start_id),
                    TreeDocOp::ReplaceTocResult { toc_id, .. } => Some(*toc_id),
                    TreeDocOp::ReplaceIndexResult { index_id, .. } => Some(*index_id),
                    TreeDocOp::ReplaceBibliographyResult { bibliography_id, .. } => {
                        Some(*bibliography_id)
                    }
                    _ => None,
                };
                !target_id.is_some_and(|id| {
                    session
                        .owning_subdoc_for_node(id)
                        .is_some_and(|e| e.locked)
                })
            });
        }
        if !ops.is_empty() {
            per_story_ops.push((scope, ops));
        }
    }

    commit_per_story_field_ops(session, per_story_ops)
}

fn exec_insert_watermark(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let section_index = opt_usize(map, "sectionIndex")?;
    let kind = opt_str(map, "spec")?
        .or(opt_str(map, "kind")?)
        .unwrap_or("text");
    let spec = match kind {
        "none" => WatermarkSpec::None,
        "text" => {
            let text = req_str(map, "text")?.to_owned();
            let font_family = opt_str(map, "fontFamily")?.map(ToOwned::to_owned);
            let color_hex = match opt_str(map, "colorHex")? {
                None => None,
                Some(raw) => Some(validate_hex_rgb(raw)?),
            };
            WatermarkSpec::Text {
                text,
                font_family,
                color_hex,
                diagonal: opt_bool(map, "diagonal")?.unwrap_or(true),
                semitransparent: opt_bool(map, "semitransparent")?.unwrap_or(true),
            }
        }
        "picture" => {
            let (bytes, inferred_mime) = read_image_payload(session, map)?;
            let content_type = opt_str(map, "contentType")?
                .map(ToOwned::to_owned)
                .or(inferred_mime)
                .unwrap_or_else(|| "image/png".to_owned());
            let scale_pct =
                validate_picture_watermark_payload(&bytes, &content_type, map.get("scalePct"))?;
            WatermarkSpec::Picture {
                image_bytes: bytes,
                content_type,
                washout: opt_bool(map, "washout")?.unwrap_or(true),
                scale_pct,
            }
        }
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported watermark spec `{other}`"
            )));
        }
    };
    session.apply_lifecycle_op(
        &LifecycleOp::SetWatermark {
            spec,
            section_index,
        },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn validate_picture_watermark_payload(
    bytes: &[u8],
    content_type: &str,
    raw_scale: Option<&Value>,
) -> Result<Option<u16>, CommandError> {
    if !content_type.starts_with("image/") {
        return Err(CommandError::BadRequest(format!(
            "unsupported watermark image MIME `{content_type}`"
        )));
    }
    if probe_image_natural_size_pt(bytes, Some(content_type)).is_none() {
        return Err(CommandError::BadRequest(
            "invalid or unsupported watermark image payload".to_owned(),
        ));
    }
    match raw_scale {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) if s.eq_ignore_ascii_case("auto") => Ok(None),
        Some(Value::Number(n)) => {
            let Some(pct) = n.as_f64() else {
                return Err(CommandError::BadRequest(
                    "`scalePct` must be `auto` or 10..=500".to_owned(),
                ));
            };
            if !pct.is_finite() || !(10.0..=500.0).contains(&pct) {
                return Err(CommandError::BadRequest(
                    "`scalePct` must be `auto` or 10..=500".to_owned(),
                ));
            }
            Ok(Some(pct.round() as u16))
        }
        Some(_) => Err(CommandError::BadRequest(
            "`scalePct` must be `auto` or 10..=500".to_owned(),
        )),
    }
}

fn exec_design_page_color(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let color_hex = match map.get("color") {
        None | Some(Value::Null) => None,
        Some(_) => {
            let raw = req_str(map, "color")?;
            if raw.eq_ignore_ascii_case("clear") || raw.eq_ignore_ascii_case("none") {
                None
            } else {
                Some(validate_hex_rgb(raw)?)
            }
        }
    };
    session.apply_lifecycle_op(
        &LifecycleOp::SetPageBackground { color_hex },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn hf_kind_str(kind: HeaderFooterKind) -> &'static str {
    match kind {
        HeaderFooterKind::Header => "header",
        HeaderFooterKind::Footer => "footer",
    }
}

fn parse_hf_kind(raw: &str) -> Result<HeaderFooterKind, CommandError> {
    match raw {
        "header" => Ok(HeaderFooterKind::Header),
        "footer" => Ok(HeaderFooterKind::Footer),
        other => Err(CommandError::BadRequest(format!(
            "unsupported header/footer kind `{other}`"
        ))),
    }
}

fn parse_hf_type(raw: &str) -> Result<HeaderFooterType, CommandError> {
    match raw {
        "default" => Ok(HeaderFooterType::Default),
        "first" => Ok(HeaderFooterType::First),
        "even" => Ok(HeaderFooterType::Even),
        other => Err(CommandError::BadRequest(format!(
            "unsupported header/footer type `{other}`"
        ))),
    }
}

fn find_hf_slot_by_rel_id(
    pkg: &rocx_store::OoxmlPackage,
    rel_id: &str,
) -> Option<(usize, HeaderFooterKind, HeaderFooterType)> {
    let sec_count = read_section_hf_state(pkg, 0).section_count;
    let pairs = [
        (HeaderFooterKind::Header, HeaderFooterType::Default),
        (HeaderFooterKind::Header, HeaderFooterType::First),
        (HeaderFooterKind::Header, HeaderFooterType::Even),
        (HeaderFooterKind::Footer, HeaderFooterType::Default),
        (HeaderFooterKind::Footer, HeaderFooterType::First),
        (HeaderFooterKind::Footer, HeaderFooterType::Even),
    ];
    for own_only in [true, false] {
        for sec_idx in 0..sec_count {
            let summary = read_section_hf_state(pkg, sec_idx);
            for (kind, hf_type) in pairs {
                let slot = summary.slot(kind, hf_type);
                if (!own_only || slot.has_own_part) && slot.rel_id.as_deref() == Some(rel_id) {
                    return Some((sec_idx, kind, hf_type));
                }
            }
        }
    }
    None
}

/// Returns the active zero-based section index for Header/Footer operations.
#[must_use]
pub fn active_header_footer_section_index(session: &EditorSession) -> usize {
    active_hf_section_and_slot(session).0
}

pub(crate) fn active_hf_section_and_slot(
    session: &EditorSession,
) -> (usize, Option<(HeaderFooterKind, HeaderFooterType, String)>) {
    if let StoryScope::HeaderFooter { rel_id } = session.selection().story() {
        if let Some((sec_idx, kind, hf_type)) = session.active_hf_context() {
            let summary = read_section_hf_state(session.package(), sec_idx);
            if sec_idx < summary.section_count
                && summary.slot(kind, hf_type).rel_id.as_deref() == Some(rel_id.as_str())
            {
                return (sec_idx, Some((kind, hf_type, rel_id.clone())));
            }
        }
        if let Some((sec_idx, kind, hf_type)) = find_hf_slot_by_rel_id(session.package(), rel_id) {
            return (sec_idx, Some((kind, hf_type, rel_id.clone())));
        }
        return (0, None);
    }
    let anchor = matches!(session.selection().story(), StoryScope::Body)
        .then(|| session.ordered_selection().start.paragraph_id);
    let (sec_idx, _) =
        super::styles::resolve_section_index_and_elem(session.package().main_part(), anchor);
    (sec_idx, None)
}

fn enter_hf_slot(
    session: &mut EditorSession,
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
    create_if_missing: bool,
) -> Result<(bool, Value), CommandError> {
    let summary = read_section_hf_state(session.package(), section_index);
    if section_index >= summary.section_count {
        return Err(CommandError::Rejected(StoreRejection::OutOfBounds));
    }
    let existing_rid = summary.slot(kind, hf_type).rel_id.clone();
    let rel_id = match existing_rid {
        Some(rid) => rid,
        None if create_if_missing => {
            session.apply_lifecycle_op(
                &LifecycleOp::CreateHeaderFooter {
                    section_index,
                    kind,
                    hf_type,
                },
                TransactionOptions::interactive(),
            )?;
            read_section_hf_state(session.package(), section_index)
                .slot(kind, hf_type)
                .rel_id
                .clone()
                .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?
        }
        None => return Err(CommandError::Rejected(StoreRejection::NodeNotFound)),
    };
    session.set_story_and_collapse(StoryScope::HeaderFooter {
        rel_id: rel_id.clone(),
    })?;
    session.set_active_hf_context(Some((section_index, kind, hf_type)));
    Ok((
        true,
        json!({
            "relId": rel_id,
            "sectionIndex": section_index,
            "kind": hf_kind_str(kind),
            "type": hf_type.as_wml_str(),
        }),
    ))
}

fn close_hf_story(session: &mut EditorSession) -> Result<(bool, Value), CommandError> {
    if !matches!(session.selection().story(), StoryScope::HeaderFooter { .. }) {
        return Ok((false, json!({})));
    }
    let (sec_idx, _) = active_hf_section_and_slot(session);
    let anchor_para = section_anchor_paragraph(session.package(), sec_idx)
        .ok()
        .flatten()
        .or_else(|| session.store().body().index().paragraphs().first().copied())
        .unwrap_or(NodeId(0));
    let main_part_id = session.package().main_part_id().clone();
    session.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: main_part_id,
            paragraph_id: anchor_para,
            utf16_offset: 0,
        },
    ))?;
    Ok((true, json!({})))
}

fn exec_hf_set_distances(
    session: &mut EditorSession,
    map: &serde_json::Map<String, Value>,
    section_index: usize,
) -> Result<(bool, Value), CommandError> {
    let header_distance_twips = opt_i32(map, "headerDistanceTwips")?;
    let footer_distance_twips = opt_i32(map, "footerDistanceTwips")?;
    if header_distance_twips.is_none() && footer_distance_twips.is_none() {
        return Err(CommandError::BadRequest(
            "setDistances requires `headerDistanceTwips` and/or `footerDistanceTwips`".to_owned(),
        ));
    }
    session.transact_story(
        StoryScope::Body,
        [TreeDocOp::SetSectionPageSetup(Box::new(
            SectionPageSetupSpec {
                header_distance_twips,
                footer_distance_twips,
                section_index: Some(section_index),
                ..SectionPageSetupSpec::default()
            },
        ))],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_hf_navigate(
    session: &mut EditorSession,
    action: &str,
    map: &serde_json::Map<String, Value>,
) -> Result<(bool, Value), CommandError> {
    let (cur_sec, cur_slot) = active_hf_section_and_slot(session);
    let cur_kind = cur_slot.as_ref().map_or(HeaderFooterKind::Header, |s| s.0);
    let cur_type = cur_slot.as_ref().map_or(HeaderFooterType::Default, |s| s.1);
    let hf_type = match opt_str(map, "type")? {
        Some(raw) => parse_hf_type(raw)?,
        None => cur_type,
    };
    let create_if_missing = opt_bool(map, "createIfMissing")?.unwrap_or(true);
    match action {
        "goToHeader" | "goToFooter" => {
            let target_sec = opt_usize(map, "sectionIndex")?.unwrap_or(cur_sec);
            let target_kind = if action == "goToHeader" {
                HeaderFooterKind::Header
            } else {
                HeaderFooterKind::Footer
            };
            enter_hf_slot(session, target_sec, target_kind, hf_type, create_if_missing)
        }
        "prevSection" | "nextSection" => {
            let base_sec = opt_usize(map, "sectionIndex")?.unwrap_or(cur_sec);
            let target_kind = match opt_str(map, "kind")? {
                Some(raw) => parse_hf_kind(raw)?,
                None => cur_kind,
            };
            let count = read_section_hf_state(session.package(), 0).section_count;
            let target_sec = if action == "prevSection" {
                base_sec
                    .checked_sub(1)
                    .ok_or(CommandError::Rejected(StoreRejection::OutOfBounds))?
            } else {
                let next = base_sec + 1;
                if next >= count {
                    return Err(CommandError::Rejected(StoreRejection::OutOfBounds));
                }
                next
            };
            enter_hf_slot(session, target_sec, target_kind, hf_type, create_if_missing)
        }
        _ => Err(CommandError::BadRequest(format!(
            "unsupported headerFooter action `{action}`"
        ))),
    }
}

fn sync_selection_after_hf_lifecycle(
    session: &mut EditorSession,
    action: &str,
    section_index: usize,
    kind: HeaderFooterKind,
    hf_type: HeaderFooterType,
) -> Result<(), CommandError> {
    let StoryScope::HeaderFooter { rel_id: cur_rid } = session.selection().story().clone() else {
        return Ok(());
    };
    if action == "delete" {
        let still_valid = session
            .package()
            .relationships()
            .find_by_id(Some(session.package().main_part_id()), &cur_rid)
            .is_some();
        if !still_valid {
            let _ = close_hf_story(session)?;
        }
        return Ok(());
    }
    if matches!(action, "linkToPrevious" | "unlinkFromPrevious") {
        let summary = read_section_hf_state(session.package(), section_index);
        if let Some(next_rid) = summary.slot(kind, hf_type).rel_id.clone() {
            session.set_story_and_collapse(StoryScope::HeaderFooter { rel_id: next_rid })?;
            session.set_active_hf_context(Some((section_index, kind, hf_type)));
        } else {
            let _ = close_hf_story(session)?;
        }
    }
    Ok(())
}

fn exec_header_footer_state(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let (active_sec, active_slot) = active_hf_section_and_slot(session);
    let section_index = opt_usize(map, "sectionIndex")?.unwrap_or(active_sec);
    let summary = read_section_hf_state(session.package(), section_index);
    if section_index >= summary.section_count {
        return Err(CommandError::Rejected(StoreRejection::OutOfBounds));
    }
    let Value::Object(mut out) = serde_json::to_value(&summary)
        .map_err(|e| CommandError::BadRequest(format!("serialize headerFooter state: {e}")))?
    else {
        return Err(CommandError::BadRequest(
            "expected JSON object for headerFooter state".to_owned(),
        ));
    };
    out.insert(
        "inHeaderFooter".to_owned(),
        Value::Bool(active_slot.is_some()),
    );
    out.insert("activeSectionIndex".to_owned(), json!(active_sec));
    out.insert(
        "activeKind".to_owned(),
        active_slot
            .as_ref()
            .map_or(Value::Null, |(k, _, _)| json!(hf_kind_str(*k))),
    );
    out.insert(
        "activeType".to_owned(),
        active_slot
            .as_ref()
            .map_or(Value::Null, |(_, t, _)| json!(t.as_wml_str())),
    );
    out.insert(
        "activeRelId".to_owned(),
        active_slot
            .as_ref()
            .map_or(Value::Null, |(_, _, r)| json!(r)),
    );
    Ok((false, Value::Object(out)))
}

fn exec_insert_header_footer(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let action = opt_str(map, "action")?.unwrap_or("create");
    let (active_sec, _) = active_hf_section_and_slot(session);
    let section_index = opt_usize(map, "sectionIndex")?.unwrap_or(active_sec);
    match action {
        "setOptions" => {
            session.apply_lifecycle_op(
                &LifecycleOp::SetSectionFurnitureOptions {
                    even_and_odd_headers: opt_bool(map, "evenAndOddHeaders")?,
                    different_first_page: opt_bool(map, "differentFirstPage")?,
                    section_index: opt_usize(map, "sectionIndex")?,
                },
                TransactionOptions::interactive(),
            )?;
            return Ok((true, json!({})));
        }
        "setDistances" => return exec_hf_set_distances(session, map, section_index),
        "close" => return close_hf_story(session),
        "goToHeader" | "goToFooter" | "prevSection" | "nextSection" => {
            return exec_hf_navigate(session, action, map);
        }
        _ => {}
    }
    let kind = parse_hf_kind(opt_str(map, "kind")?.unwrap_or("header"))?;
    let hf_type = parse_hf_type(opt_str(map, "type")?.unwrap_or("default"))?;
    if action == "enter" {
        let create_if_missing = opt_bool(map, "createIfMissing")?.unwrap_or(false);
        return enter_hf_slot(session, section_index, kind, hf_type, create_if_missing);
    }
    let op = match action {
        "create" => LifecycleOp::CreateHeaderFooter {
            section_index,
            kind,
            hf_type,
        },
        "delete" => LifecycleOp::DeleteHeaderFooter {
            section_index,
            kind,
            hf_type,
        },
        "linkToPrevious" => LifecycleOp::LinkToPrevious {
            section_index,
            kind,
            hf_type,
        },
        "unlinkFromPrevious" => LifecycleOp::UnlinkFromPrevious {
            section_index,
            kind,
            hf_type,
        },
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported headerFooter action `{other}`"
            )));
        }
    };
    session.apply_lifecycle_op(&op, TransactionOptions::interactive())?;
    sync_selection_after_hf_lifecycle(session, action, section_index, kind, hf_type)?;
    Ok((true, json!({})))
}

fn exec_insert_footnote(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_insert_note(session, params, NoteKind::Footnote)
}

fn exec_insert_endnote(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_insert_note(session, params, NoteKind::Endnote)
}

fn exec_insert_note(
    session: &mut EditorSession,
    params: &Value,
    note_kind: NoteKind,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    if !matches!(session.selection().story(), StoryScope::Body) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            localized_reason(session, "disabledReason.bodyOnlyNote"),
        )));
    }
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    let text = opt_str(map, "text")?.unwrap_or("").to_owned();
    session.apply_lifecycle_op(
        &LifecycleOp::InsertNote {
            note_kind,
            paragraph_id,
            offset,
            text,
        },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_insert_content_control(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let inline = opt_bool(map, "inline")?.unwrap_or(true);
    let anchor_id = opt_node_id(map, "anchorId")?.unwrap_or(ordered.start.paragraph_id);
    let range = if inline {
        let s = opt_usize(map, "start")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
        let e = opt_usize(map, "end")?.unwrap_or(
            if ordered.start.paragraph_id == ordered.end.paragraph_id {
                u32_to_usize(ordered.end.utf16_offset)
            } else {
                s
            },
        );
        Some((s, e))
    } else {
        None
    };
    let kind = parse_content_control_kind(map, session.security_providers().signature())?;
    let lock = parse_opt_sdt_lock(opt_str(map, "lock")?)?;
    let alias = opt_str(map, "alias")?.map(ToOwned::to_owned);
    let tag = opt_str(map, "tag")?.map(ToOwned::to_owned);
    let placeholder = opt_str(map, "placeholder")?.map(ToOwned::to_owned);
    let tab_index = opt_u32(map, "tabIndex")?;
    let required = opt_bool(map, "required")?.unwrap_or(false);
    let validation = map
        .get("validation")
        .map(parse_form_validation_rule_value)
        .transpose()?
        .flatten();
    let insert_after = opt_bool(map, "insertAfter")?.unwrap_or(true);
    check_insert_sdt_anchor_unprotected(session, &story, anchor_id)?;

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertContentControl {
            anchor_id,
            range,
            kind,
            alias,
            tag,
            lock,
            placeholder,
            tab_index,
            required,
            validation,
            insert_after,
        }],
        TransactionOptions::interactive(),
    )?;
    let sdt_id = story_part(session.package(), &story).and_then(|part| {
        change
            .created_nodes
            .iter()
            .copied()
            .find(|&id| find_element_in_part(part, id).is_some_and(|e| e.is_wml("sdt")))
    });
    if let Some(id) = sdt_id {
        session.selection_mut_direct().set_selected_sdt(Some(id));
    }
    Ok((true, json!({ "sdtId": sdt_id.map(|id| id.0) })))
}

fn resolve_target_sdt_id(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<NodeId, CommandError> {
    opt_node_id(map, "sdtId")?
        .or_else(|| session.selection().selected_sdt())
        .or_else(|| ancestor_sdt_id(session))
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(localized_reason(
                session,
                "disabledReason.noContentControl",
            )))
        })
}

fn collect_elem_para_ids(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.kind == NodeKind::Paragraph {
        out.push(elem.id);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_elem_para_ids(ce, out);
        }
    }
}

fn resolve_target_node_pids(part: &OoxmlPart, node_id: NodeId) -> Option<Vec<NodeId>> {
    let elem = find_element_in_part(part, node_id)?;
    let mut pids = Vec::new();
    collect_elem_para_ids(elem, &mut pids);
    if pids.is_empty()
        && let Some(enc) = find_enclosing_para_of(&part.root, node_id, None)
    {
        pids.push(enc);
    }
    Some(pids)
}

fn check_insert_sdt_anchor_unprotected(
    session: &EditorSession,
    story: &StoryScope,
    anchor_id: NodeId,
) -> Result<(), CommandError> {
    let Some((part_id, part)) = super::story_part_and_id(session.package(), story) else {
        return Ok(());
    };
    let Some(pids) = resolve_target_node_pids(part, anchor_id) else {
        return Ok(());
    };
    if pids.is_empty() {
        check_forms_protection_for_pids(session, story, &part_id, &[])?;
        if is_node_content_locked(&part.root, anchor_id, false) {
            return Err(CommandError::Rejected(StoreRejection::ContentControlLocked));
        }
        return Ok(());
    }
    check_paragraphs_unprotected(session, story, &part_id, &part.root, &pids)
}

fn check_forms_protection_for_pids(
    session: &EditorSession,
    story: &StoryScope,
    part_id: &PartId,
    pids: &[NodeId],
) -> Result<(), CommandError> {
    let prot = read_document_protection(session.package());
    if !prot.enforced || prot.edit != DocumentProtectionEdit::Forms {
        return Ok(());
    }
    let check_idx = |idx: &PartIndex| {
        pids.is_empty()
            || pids
                .iter()
                .any(|&pid| is_paragraph_forms_protected(session.package(), part_id, idx, pid))
    };
    let blocked = if let Some(story_store) = session.store().open_story(story) {
        check_idx(story_store.index())
    } else if let Some(part) = story_part(session.package(), story) {
        check_idx(&PartIndex::build(part))
    } else {
        true
    };
    if blocked {
        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
    }
    Ok(())
}

fn check_sdt_forms_unprotected(
    session: &EditorSession,
    story: &StoryScope,
    sdt_id: NodeId,
) -> Result<(), CommandError> {
    let Some((part_id, part)) = super::story_part_and_id(session.package(), story) else {
        return Ok(());
    };
    let Some(pids) = resolve_target_node_pids(part, sdt_id) else {
        return Ok(());
    };
    check_forms_protection_for_pids(session, story, &part_id, &pids)
}

fn resolve_story_and_part_matching<F>(
    session: &EditorSession,
    node_id: NodeId,
    matches: F,
) -> Option<(StoryScope, PartId, &OoxmlPart, &OoxmlElement)>
where
    F: Fn(&OoxmlPackage, &PartId, &OoxmlElement) -> bool,
{
    let cur = session.selection().story().clone();
    let pkg = session.package();
    if let Some((pid, p)) = story_part_and_id(pkg, &cur)
        && let Some(el) = find_element_in_part(p, node_id)
        && matches(pkg, &pid, el)
    {
        return Some((cur, pid, p, el));
    }
    if let Some((pid, p)) = story_part_and_id(pkg, &StoryScope::Body)
        && let Some(el) = find_element_in_part(p, node_id)
        && matches(pkg, &pid, el)
    {
        return Some((StoryScope::Body, pid, p, el));
    }
    for note_kind in [NoteKind::Footnote, NoteKind::Endnote] {
        let scope = StoryScope::NotesPart { note_kind };
        if let Some((pid, p)) = story_part_and_id(pkg, &scope)
            && let Some(el) = find_element_in_part(p, node_id)
            && matches(pkg, &pid, el)
        {
            return Some((scope, pid, p, el));
        }
    }
    for rel in pkg.relationships().for_owner(Some(pkg.main_part_id())) {
        if rel.rel_type == REL_TYPE_HEADER || rel.rel_type == REL_TYPE_FOOTER {
            let scope = StoryScope::HeaderFooter {
                rel_id: rel.id.clone(),
            };
            if let Some((pid, p)) = story_part_and_id(pkg, &scope)
                && let Some(el) = find_element_in_part(p, node_id)
                && matches(pkg, &pid, el)
            {
                return Some((scope, pid, p, el));
            }
        }
    }
    None
}

fn story_scope_for_part_id(pkg: &OoxmlPackage, target_part_id: &PartId) -> Option<StoryScope> {
    if target_part_id == pkg.main_part_id() {
        return Some(StoryScope::Body);
    }
    for note_kind in [NoteKind::Footnote, NoteKind::Endnote] {
        let scope = StoryScope::NotesPart { note_kind };
        if story_part_and_id(pkg, &scope).is_some_and(|(pid, _)| &pid == target_part_id) {
            return Some(scope);
        }
    }
    for rel in pkg.relationships().for_owner(Some(pkg.main_part_id())) {
        if rel.rel_type == REL_TYPE_HEADER || rel.rel_type == REL_TYPE_FOOTER {
            let scope = StoryScope::HeaderFooter {
                rel_id: rel.id.clone(),
            };
            if story_part_and_id(pkg, &scope).is_some_and(|(pid, _)| &pid == target_part_id) {
                return Some(scope);
            }
        }
    }
    None
}

fn resolve_story_for_sdt(session: &EditorSession, sdt_id: NodeId) -> StoryScope {
    resolve_story_and_part_matching(session, sdt_id, |_, _, el| {
        el.kind == NodeKind::ContentControl
    })
    .map_or_else(
        || session.selection().story().clone(),
        |(story, _, _, _)| story,
    )
}

fn parse_picture_sdt_value(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<ContentControlValue, CommandError> {
    let has_image_payload =
        map.contains_key("bytesBase64") || map.contains_key("path") || map.contains_key("bytes");
    if has_image_payload {
        let (image_bytes, inferred_mime) = read_image_payload(session, map)?;
        let content_type = opt_str(map, "contentType")?
            .map(ToOwned::to_owned)
            .or(inferred_mime)
            .ok_or_else(|| {
                CommandError::BadRequest("picture SDT value requires `contentType`".to_owned())
            })?;
        let alt_text = opt_str(map, "altText")?.map(ToOwned::to_owned);
        return Ok(ContentControlValue::Picture {
            image_bytes,
            content_type,
            alt_text,
        });
    }
    let alt_text = parse_double_opt_str(map, "altText")?.ok_or_else(|| {
        CommandError::BadRequest("picture SDT value requires image payload or `altText`".to_owned())
    })?;
    let normalized = alt_text.and_then(|s| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    });
    Ok(ContentControlValue::PictureAltText(normalized))
}

fn exec_set_content_control_value(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let sdt_id = resolve_target_sdt_id(session, map)?;
    let value = if opt_str(map, "kind")? == Some("picture")
        || map.contains_key("bytesBase64")
        || map.contains_key("path")
        || map.contains_key("bytes")
        || map.contains_key("altText")
    {
        parse_picture_sdt_value(session, map)?
    } else if let Some(checked) = opt_bool(map, "checked")? {
        ContentControlValue::Checkbox(checked)
    } else if map.contains_key("fullDate") || opt_str(map, "kind")? == Some("date") {
        let full_date = opt_str(map, "fullDate")?.map(ToOwned::to_owned);
        let display_text = opt_str(map, "displayText")?
            .or(opt_str(map, "value")?)
            .unwrap_or("")
            .to_owned();
        ContentControlValue::Date {
            full_date,
            display_text,
        }
    } else if opt_str(map, "kind")? == Some("list") {
        ContentControlValue::ListValue(req_str(map, "value")?.to_owned())
    } else {
        ContentControlValue::Text(req_str(map, "value")?.to_owned())
    };
    let story = resolve_story_for_sdt(session, sdt_id);
    session.transact_story(
        story,
        [TreeDocOp::SetContentControlValue { sdt_id, value }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn parse_nullable_u32(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<u32>>, CommandError> {
    if !map.contains_key(key) {
        return Ok(None);
    }
    match opt_u32(map, key)? {
        Some(v) => Ok(Some(Some(v))),
        None => Ok(Some(None)),
    }
}

fn parse_nullable_validation(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Option<FormValidationRule>>, CommandError> {
    let Some(raw) = map.get("validation") else {
        return Ok(None);
    };
    Ok(Some(parse_form_validation_rule_value(raw)?))
}

fn exec_form_set_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let sdt_id = resolve_target_sdt_id(session, map)?;
    let alias = parse_double_opt_str(map, "alias")?;
    let tag = parse_double_opt_str(map, "tag")?;
    let lock = parse_opt_sdt_lock(opt_str(map, "lock")?)?;
    let placeholder = parse_double_opt_str(map, "placeholder")?;
    let tab_index = parse_nullable_u32(map, "tabIndex")?;
    let required = opt_bool(map, "required")?;
    let validation = parse_nullable_validation(map)?;
    let kind = if map.get("kind").is_some_and(|v| !v.is_null()) {
        Some(parse_content_control_kind(
            map,
            session.security_providers().signature(),
        )?)
    } else {
        None
    };

    let story = resolve_story_for_sdt(session, sdt_id);
    check_sdt_forms_unprotected(session, &story, sdt_id)?;
    session.transact_story(
        story,
        [TreeDocOp::SetContentControlProperties {
            sdt_id,
            alias,
            tag,
            lock,
            placeholder,
            tab_index,
            required,
            validation,
            kind,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "sdtId": sdt_id.0 })))
}

fn exec_form_remove_control(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let sdt_id = resolve_target_sdt_id(session, map)?;
    let keep_content = opt_bool(map, "keepContent")?.unwrap_or(false);
    let story = resolve_story_for_sdt(session, sdt_id);
    check_sdt_forms_unprotected(session, &story, sdt_id)?;
    session.transact_story(
        story,
        [TreeDocOp::RemoveContentControl {
            sdt_id,
            keep_content,
        }],
        TransactionOptions::interactive(),
    )?;
    if session.selection().selected_sdt() == Some(sdt_id) {
        session.selection_mut_direct().set_selected_sdt(None);
    }
    session.normalize_selection_after_mutation();
    Ok((true, json!({ "sdtId": sdt_id.0 })))
}

fn exec_form_toggle_checkbox(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let sdt_id = resolve_target_sdt_id(session, map)?;
    let explicit = opt_bool(map, "checked")?;
    let controls = list_document_content_controls(session.package());
    let summary = controls.iter().find(|c| c.sdt_id == sdt_id);
    let current_checked = match summary {
        Some(c) => match c.kind {
            ContentControlKind::Checkbox { checked } => checked,
            _ => {
                return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                    "form.toggleCheckbox target must be a checkbox content control".to_owned(),
                )));
            }
        },
        None => {
            for part in session.package().parts().values() {
                if let Some(el) = find_element_in_part(part, sdt_id)
                    && is_signature_sdt(el)
                {
                    rocx_store::authorize_signature_sdt_provider(Some(
                        session.security_providers().signature(),
                    ))
                    .map_err(CommandError::Rejected)?;
                    return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                        "form.toggleCheckbox target must be a checkbox content control".to_owned(),
                    )));
                }
            }
            return Err(CommandError::Rejected(StoreRejection::NodeNotFound));
        }
    };
    let next_checked = explicit.unwrap_or(!current_checked);
    let story = resolve_story_for_sdt(session, sdt_id);
    session.transact_story(
        story,
        [TreeDocOp::SetContentControlValue {
            sdt_id,
            value: ContentControlValue::Checkbox(next_checked),
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "sdtId": sdt_id.0, "checked": next_checked })))
}

fn control_summary_to_json(c: &ContentControlSummary) -> Value {
    let mut gallery: Option<&str> = None;
    let mut category: Option<&str> = None;
    let mut unique: Option<bool> = None;
    let mut section_title: Option<&str> = None;
    let mut allow_insert_delete: Option<bool> = None;
    let (kind_str, checked, combo_box, items, format, locale) = match &c.kind {
        ContentControlKind::PlainText => ("plainText", None, None, None, None, None),
        ContentControlKind::RichText => ("richText", None, None, None, None, None),
        ContentControlKind::Picture => ("picture", None, None, None, None, None),
        ContentControlKind::SignatureLine => ("signatureLine", None, None, None, None, None),
        ContentControlKind::Checkbox { checked } => {
            ("checkbox", Some(*checked), None, None, None, None)
        }
        ContentControlKind::Dropdown { items, combo_box } => (
            if *combo_box { "comboBox" } else { "dropdown" },
            None,
            Some(*combo_box),
            Some(
                items
                    .iter()
                    .map(|it| json!({ "displayText": it.display_text, "value": it.value }))
                    .collect::<Vec<_>>(),
            ),
            None,
            None,
        ),
        ContentControlKind::Date { format, locale } => (
            "date",
            None,
            None,
            None,
            format.as_deref(),
            locale.as_deref(),
        ),
        ContentControlKind::Group => ("group", None, None, None, None, None),
        ContentControlKind::Equation => ("equation", None, None, None, None, None),
        ContentControlKind::Citation => ("citation", None, None, None, None, None),
        ContentControlKind::Bibliography => ("bibliography", None, None, None, None, None),
        ContentControlKind::DocPartObj {
            gallery: g,
            category: cat,
            unique: u,
        } => {
            gallery = g.as_deref();
            category = cat.as_deref();
            unique = Some(*u);
            ("docPartObj", None, None, None, None, None)
        }
        ContentControlKind::DocPartList {
            gallery: g,
            category: cat,
            unique: u,
        } => {
            gallery = g.as_deref();
            category = cat.as_deref();
            unique = Some(*u);
            ("docPartList", None, None, None, None, None)
        }
        ContentControlKind::RepeatingSection {
            section_title: st,
            allow_insert_delete: aid,
        } => {
            section_title = st.as_deref();
            allow_insert_delete = Some(*aid);
            ("repeatingSection", None, None, None, None, None)
        }
        ContentControlKind::RepeatingSectionItem => {
            ("repeatingSectionItem", None, None, None, None, None)
        }
    };
    json!({
        "sdtId": c.sdt_id.0,
        "partId": c.part_id.as_str(),
        "kind": kind_str,
        "alias": c.alias,
        "tag": c.tag,
        "lock": c.lock,
        "placeholder": c.placeholder,
        "showingPlaceholder": c.showing_placeholder,
        "tabIndex": c.tab_index,
        "required": c.required,
        "validation": c.validation,
        "value": c.current_value,
        "fullDate": c.full_date,
        "pictureAlt": c.picture_alt,
        "validationError": c.validation_error,
        "inTableCell": c.in_table_cell,
        "documentOrder": c.document_order,
        "checked": checked,
        "comboBox": combo_box,
        "items": items,
        "format": format,
        "locale": locale,
        "gallery": gallery,
        "category": category,
        "unique": unique,
        "sectionTitle": section_title,
        "allowInsertDelete": allow_insert_delete,
    })
}

fn exec_form_list_controls(
    session: &mut EditorSession,
    _params: &Value,
) -> Result<(bool, Value), CommandError> {
    let controls: Vec<Value> = list_document_content_controls(session.package())
        .iter()
        .map(control_summary_to_json)
        .collect();
    Ok((false, json!({ "controls": controls })))
}

fn exec_form_validate_all(
    session: &mut EditorSession,
    _params: &Value,
) -> Result<(bool, Value), CommandError> {
    let controls = list_document_content_controls(session.package());
    let errors: Vec<Value> = controls
        .iter()
        .filter_map(|c| {
            c.validation_error.as_deref().map(|msg| {
                json!({
                    "sdtId": c.sdt_id.0,
                    "alias": c.alias,
                    "tag": c.tag,
                    "message": msg,
                })
            })
        })
        .collect();
    Ok((
        false,
        json!({
            "valid": errors.is_empty(),
            "errorCount": errors.len(),
            "totalControls": controls.len(),
            "errors": errors,
        }),
    ))
}

fn find_first_para_in_elem(elem: &OoxmlElement) -> Option<NodeId> {
    if elem.kind == NodeKind::Paragraph {
        return Some(elem.id);
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element()
            && let Some(found) = find_first_para_in_elem(ce)
        {
            return Some(found);
        }
    }
    None
}

fn find_enclosing_para_of(
    elem: &OoxmlElement,
    target: NodeId,
    cur_p: Option<NodeId>,
) -> Option<NodeId> {
    let next_p = if elem.kind == NodeKind::Paragraph {
        Some(elem.id)
    } else {
        cur_p
    };
    if elem.id == target {
        return next_p;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element()
            && let Some(found) = find_enclosing_para_of(ce, target, next_p)
        {
            return Some(found);
        }
    }
    None
}

fn exec_form_next_field(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    navigate_form_field(session, params, true)
}

fn exec_form_prev_field(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    navigate_form_field(session, params, false)
}

fn navigate_form_field(
    session: &mut EditorSession,
    params: &Value,
    forward: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let controls = list_document_content_controls(session.package());
    if controls.is_empty() {
        return Ok((false, json!({ "sdtId": Value::Null })));
    }
    let anchor = opt_node_id(map, "fromSdtId")?
        .or_else(|| session.selection().selected_sdt())
        .or_else(|| ancestor_sdt_id(session));
    let target_idx = match anchor.and_then(|id| controls.iter().position(|c| c.sdt_id == id)) {
        Some(pos) if forward => (pos + 1) % controls.len(),
        Some(pos) => (pos + controls.len() - 1) % controls.len(),
        None if forward => 0,
        None => controls.len() - 1,
    };
    let target = &controls[target_idx];
    let target_story = resolve_story_for_sdt(session, target.sdt_id);
    if let Some((part_id, part)) = super::story_part_and_id(session.package(), &target_story) {
        let para_id = find_element_in_part(part, target.sdt_id)
            .and_then(find_first_para_in_elem)
            .or_else(|| find_enclosing_para_of(&part.root, target.sdt_id, None));
        if let Some(pid) = para_id {
            let start_u16 = find_element_in_part(part, pid)
                .and_then(|p| inline_sdt_start_utf16(p, target.sdt_id))
                .and_then(|off| u32::try_from(off).ok())
                .unwrap_or(0);
            session.selection_mut_direct().set_story_and_collapse(
                target_story,
                CaretPosition {
                    part_id,
                    paragraph_id: pid,
                    utf16_offset: start_u16,
                },
            );
        }
    }
    session
        .selection_mut_direct()
        .set_selected_sdt(Some(target.sdt_id));
    Ok((
        false,
        json!({
            "sdtId": target.sdt_id.0,
            "alias": target.alias,
            "tag": target.tag,
            "tabIndex": target.tab_index,
        }),
    ))
}

fn exec_form_design_mode(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let next = opt_bool(map, "enabled")?.unwrap_or(!session.form_design_mode());
    session.set_form_design_mode(next);
    Ok((false, json!({ "designMode": next })))
}

fn exec_legacy_checkbox(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let fld_char_id = super::req_node_id(map, "fldCharId")?;
    let checked = opt_bool(map, "checked")?
        .ok_or_else(|| CommandError::BadRequest("missing boolean `checked`".to_owned()))?;
    let story = resolve_story_for_sdt(session, fld_char_id);
    session.transact_story(
        story,
        [TreeDocOp::SetLegacyCheckbox {
            fld_char_id,
            checked,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((
        true,
        json!({ "fldCharId": fld_char_id.0, "checked": checked }),
    ))
}

fn exec_legacy_dropdown(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let fld_char_id = super::req_node_id(map, "fldCharId")?;
    let selected_index = req_usize(map, "selectedIndex")?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetLegacyDropdown {
            fld_char_id,
            selected_index,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_legacy_text_default(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let fld_char_id = super::req_node_id(map, "fldCharId")?;
    let default_text = req_str(map, "defaultText")?.to_owned();
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetTextFormFieldDefault {
            fld_char_id,
            default_text,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn opt_u16_bounded(
    map: &serde_json::Map<String, Value>,
    key: &str,
    min: u16,
    max: u16,
) -> Result<Option<u16>, CommandError> {
    let Some(val) = map.get(key) else {
        return Ok(None);
    };
    let n = val
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
        .ok_or_else(|| {
            CommandError::BadRequest(format!("invalid `{key}`: expected integer in {min}..={max}"))
        })?;
    if n < min || n > max {
        return Err(CommandError::BadRequest(format!(
            "invalid `{key}` ({n}): must be in {min}..={max}"
        )));
    }
    Ok(Some(n))
}

fn opt_usize_arg(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<usize>, CommandError> {
    let Some(val) = map.get(key) else {
        return Ok(None);
    };
    let n = val
        .as_u64()
        .and_then(|v| usize::try_from(v).ok())
        .ok_or_else(|| {
            CommandError::BadRequest(format!("invalid `{key}`: expected non-negative integer"))
        })?;
    Ok(Some(n))
}

fn parse_legacy_form_field_spec(
    map: &serde_json::Map<String, Value>,
) -> Result<LegacyFormFieldSpec, CommandError> {
    let raw_kind = req_str(map, "kind")?;
    let kind = match raw_kind {
        "text" | "formText" | "FORMTEXT" => LegacyFormFieldKind::TextInput {
            default_text: opt_str(map, "defaultText")?.map(ToOwned::to_owned),
            max_length: opt_u16_bounded(map, "maxLength", 1, 32_767)?,
            format: opt_str(map, "format")?.map(ToOwned::to_owned),
            text_type: opt_str(map, "textType")?.map(ToOwned::to_owned),
        },
        "checkbox" | "checkBox" | "FORMCHECKBOX" => LegacyFormFieldKind::CheckBox {
            checked: opt_bool(map, "checked")?.unwrap_or(false),
            size_half_pt: opt_u16_bounded(map, "sizeHalfPt", 2, 3_168)?,
        },
        "dropdown" | "dropDown" | "FORMDROPDOWN" => {
            let entries = map
                .get("entries")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(Value::as_str)
                        .map(ToOwned::to_owned)
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let selected_index = opt_usize_arg(map, "selectedIndex")?.unwrap_or(0);
            LegacyFormFieldKind::DropDown {
                entries,
                selected_index,
            }
        }
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported legacy form field kind `{other}`"
            )));
        }
    };
    Ok(LegacyFormFieldSpec {
        name: opt_str(map, "name")?.map(ToOwned::to_owned),
        enabled: opt_bool(map, "enabled")?.unwrap_or(true),
        calc_on_exit: opt_bool(map, "calcOnExit")?.unwrap_or(false),
        help_text: opt_str(map, "helpText")?.map(ToOwned::to_owned),
        status_text: opt_str(map, "statusText")?.map(ToOwned::to_owned),
        kind,
    })
}

fn exec_insert_legacy_form_field(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let spec = parse_legacy_form_field_spec(map)?;
    let sel = session.selection().clone();
    let story = sel.story().clone();
    let paragraph_id = sel.focus().paragraph_id;
    let offset = sel.focus().utf16_offset as usize;
    session.transact_story(
        story,
        [TreeDocOp::InsertLegacyFormField {
            paragraph_id,
            offset,
            spec,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((
        true,
        json!({ "paragraphId": paragraph_id.0, "offset": offset }),
    ))
}

fn exec_insert_repeating_section_item(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let repeating_section_id = super::req_node_id(map, "sdtId")?;
    let index = map
        .get("index")
        .or_else(|| map.get("afterIndex"))
        .and_then(Value::as_u64)
        .and_then(|v| usize::try_from(v).ok());
    let story = resolve_story_for_sdt(session, repeating_section_id);
    session.transact_story(
        story,
        [TreeDocOp::InsertRepeatingSectionItem {
            repeating_section_id,
            index,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "sdtId": repeating_section_id.0 })))
}

fn exec_duplicate_repeating_section_item(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let item_sdt_id = super::req_node_id(map, "sdtId")?;
    let insert_after = opt_bool(map, "insertAfter")?.unwrap_or(true);
    let story = resolve_story_for_sdt(session, item_sdt_id);
    session.transact_story(
        story,
        [TreeDocOp::DuplicateRepeatingSectionItem {
            item_sdt_id,
            insert_after,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "sdtId": item_sdt_id.0 })))
}

fn exec_remove_repeating_section_item(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let item_sdt_id = super::req_node_id(map, "sdtId")?;
    let story = resolve_story_for_sdt(session, item_sdt_id);
    session.transact_story(
        story,
        [TreeDocOp::RemoveRepeatingSectionItem { item_sdt_id }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "sdtId": item_sdt_id.0 })))
}

fn exec_reorder_repeating_section_item(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let item_sdt_id = super::req_node_id(map, "sdtId")?;
    let target_index = req_usize(map, "targetIndex")?;
    let story = resolve_story_for_sdt(session, item_sdt_id);
    session.transact_story(
        story,
        [TreeDocOp::ReorderRepeatingSectionItem {
            item_sdt_id,
            target_index,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "sdtId": item_sdt_id.0 })))
}

const EMU_PER_PT: f64 = 12_700.0;
const MIN_DRAWING_EMU: i64 = 9_525;
const MAX_DRAWING_EMU: i64 = 27_273_042_316_900;
const FALLBACK_SQUARE_EMU: i64 = 914_400;

fn pt_to_clamped_emu(pt: f64) -> i64 {
    (pt * EMU_PER_PT)
        .round()
        .clamp(MIN_DRAWING_EMU as f64, MAX_DRAWING_EMU as f64) as i64
}

fn scale_other_dimension_emu(given_emu: i64, num_pt: f64, den_pt: f64) -> i64 {
    if den_pt > 0.0 && num_pt.is_finite() && den_pt.is_finite() {
        ((given_emu as f64) * (num_pt / den_pt))
            .round()
            .clamp(MIN_DRAWING_EMU as f64, MAX_DRAWING_EMU as f64) as i64
    } else {
        given_emu
    }
}

fn resolve_insert_image_emu(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
    bytes: &[u8],
    content_type: &str,
    paragraph_id: NodeId,
) -> Result<(i64, i64), CommandError> {
    let opt_w = opt_i64(map, "widthEmu")?;
    let opt_h = opt_i64(map, "heightEmu")?;
    match (opt_w, opt_h) {
        (Some(w), Some(h)) => Ok((w, h)),
        (Some(w), None) => {
            let h = probe_image_natural_size_pt(bytes, Some(content_type))
                .map_or(w, |(nw, nh)| scale_other_dimension_emu(w, nh, nw));
            Ok((w, h))
        }
        (None, Some(h)) => {
            let w = probe_image_natural_size_pt(bytes, Some(content_type))
                .map_or(h, |(nw, nh)| scale_other_dimension_emu(h, nw, nh));
            Ok((w, h))
        }
        (None, None) => {
            let Some((nw_pt, nh_pt)) = probe_image_natural_size_pt(bytes, Some(content_type))
            else {
                return Ok((FALLBACK_SQUARE_EMU, FALLBACK_SQUARE_EMU));
            };
            let bounds = resolve_section_content_size_pt(session.package(), Some(paragraph_id));
            let (fit_w_pt, fit_h_pt) = fit_image_size_to_bounds_pt(
                nw_pt,
                nh_pt,
                bounds.column_width_pt,
                bounds.margin_height_pt,
                false,
            );
            Ok((pt_to_clamped_emu(fit_w_pt), pt_to_clamped_emu(fit_h_pt)))
        }
    }
}

fn exec_image_insert(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let (bytes, inferred_mime) = read_image_payload(session, map)?;
    let content_type = opt_str(map, "contentType")?
        .map(ToOwned::to_owned)
        .or(inferred_mime)
        .unwrap_or_else(|| "image/png".to_owned());
    let name = opt_str(map, "name")?.unwrap_or("Picture").to_owned();
    if !is_xml_safe(&name) {
        return Err(CommandError::BadRequest("invalid image name".to_owned()));
    }
    let alt_text = opt_str(map, "altText")?.map(ToOwned::to_owned);
    let anchor = parse_optional_drawing_anchor(map.get("anchor"))?;
    let is_inline = anchor.is_none();

    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    let (width_emu, height_emu) =
        resolve_insert_image_emu(session, map, &bytes, &content_type, paragraph_id)?;

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertDrawing {
            paragraph_id,
            offset,
            width_emu,
            height_emu,
            content_type,
            bytes,
            name,
            alt_text,
            anchor,
        }],
        TransactionOptions::interactive(),
    )?;
    let drawing_id =
        story_part(session.package(), &story).and_then(|part| {
            change.created_nodes.iter().copied().find(|&id| {
                find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Drawing)
            })
        });
    if let Some(id) = drawing_id {
        if is_inline {
            let part_id = story_part_and_id(session.package(), &story)
                .map(|(pid, _)| pid)
                .unwrap_or_else(|| session.selection().part_id().clone());
            let next_offset = u32::try_from(offset.saturating_add(1)).unwrap_or(u32::MAX);
            let mut next_sel = crate::selection::DocumentSelection::collapsed(
                story.clone(),
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id,
                    utf16_offset: next_offset,
                },
            );
            next_sel.set_selected_drawing(Some(id));
            let _ = session.set_selection(next_sel);
        } else {
            session
                .selection_mut_direct()
                .set_selected_drawing(Some(id));
        }
    }
    Ok((
        true,
        json!({
            "drawingId": drawing_id.map(|id| id.0),
            "widthEmu": width_emu,
            "heightEmu": height_emu,
        }),
    ))
}

pub(crate) fn delete_selected_drawing_or_embedded_op(
    session: &EditorSession,
    node_id: NodeId,
) -> TreeDocOp {
    let story = session.selection().story();
    if let Some((part_id, part)) = story_part_and_id(session.package(), story)
        && let Some(elem) = find_element_in_part(part, node_id)
    {
        let is_media_or_ole = elem.kind == NodeKind::EmbeddedObject
            || (elem.kind == NodeKind::Drawing
                && read_embedded_object_summary(session.package(), &part_id, elem, None).is_some());
        if is_media_or_ole {
            return TreeDocOp::DeleteEmbeddedObject { node_id };
        }
    }
    TreeDocOp::DeleteDrawing {
        drawing_id: node_id,
    }
}

fn exec_image_delete(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let story = session.selection().story().clone();
    let op = delete_selected_drawing_or_embedded_op(session, drawing_id);
    session.transact_story(story, [op], TransactionOptions::interactive())?;
    if session.selection().selected_drawing() == Some(drawing_id) {
        session.selection_mut_direct().set_selected_drawing(None);
    }
    Ok((true, json!({})))
}

fn exec_image_resize(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let width_emu = req_i64(map, "widthEmu")?;
    let height_emu = req_i64(map, "heightEmu")?;
    let position = parse_optional_drawing_position(map.get("position"))?;
    let story = session.selection().story().clone();
    let mut ops = vec![TreeDocOp::ResizeDrawing {
        drawing_id,
        width_emu,
        height_emu,
    }];
    if let Some(pos) = position {
        ops.push(TreeDocOp::PositionDrawing {
            drawing_id,
            position: pos,
        });
    }
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

fn exec_image_position(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let pos_obj = match map.get("position") {
        Some(raw) => raw
            .as_object()
            .ok_or_else(|| CommandError::BadRequest("`position` must be an object".to_owned()))?,
        None => map,
    };
    let position = parse_drawing_position(pos_obj)?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::PositionDrawing {
            drawing_id,
            position,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn reject_media_or_ole_picture_op(
    session: &EditorSession,
    node_id: NodeId,
) -> Result<(), CommandError> {
    let story = session.selection().story();
    if let Some((part_id, part)) = story_part_and_id(session.package(), story)
        && let Some(elem) = find_element_in_part(part, node_id)
        && read_embedded_object_summary(session.package(), &part_id, elem, None).is_some()
    {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "embedded media and OLE cards do not support Picture crop, replace, opacity, effects, or compress actions"
                .to_owned(),
        )));
    }
    Ok(())
}

fn exec_image_crop(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    reject_media_or_ole_picture_op(session, drawing_id)?;
    let crop = DrawingCrop {
        left: req_i32(map, "left")?,
        top: req_i32(map, "top")?,
        right: req_i32(map, "right")?,
        bottom: req_i32(map, "bottom")?,
    };
    let resize = match (opt_i64(map, "widthEmu")?, opt_i64(map, "heightEmu")?) {
        (Some(w), Some(h)) => Some((w, h)),
        (None, None) => None,
        _ => {
            return Err(CommandError::BadRequest(
                "`widthEmu` and `heightEmu` must both be provided together".to_owned(),
            ));
        }
    };
    let position = parse_optional_drawing_position(map.get("position"))?;
    let story = session.selection().story().clone();
    let mut ops = vec![TreeDocOp::CropDrawing { drawing_id, crop }];
    if let Some((width_emu, height_emu)) = resize {
        ops.push(TreeDocOp::ResizeDrawing {
            drawing_id,
            width_emu,
            height_emu,
        });
    }
    if let Some(pos) = position {
        ops.push(TreeDocOp::PositionDrawing {
            drawing_id,
            position: pos,
        });
    }
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

fn exec_image_wrap(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let (wrap, default_behind) = parse_drawing_wrap_with_default_behind(map)?;
    let is_inline = wrap == DrawingWrap::Inline;
    let explicit_behind = opt_bool(map, "behindDoc")?;
    let story = session.selection().story().clone();
    let mut ops = vec![TreeDocOp::SetDrawingWrap { drawing_id, wrap }];
    if !is_inline {
        ops.push(TreeDocOp::SetDrawingBehindDoc {
            drawing_id,
            behind_doc: explicit_behind.unwrap_or(default_behind),
        });
    }
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({})))
}

fn parse_opacity_pct_1000(map: &serde_json::Map<String, Value>) -> Result<i32, CommandError> {
    if let Some(raw_1000) = opt_i32(map, "opacity1000")? {
        if !(0..=100_000).contains(&raw_1000) {
            return Err(CommandError::BadRequest(
                "`opacity1000` must be between 0 and 100000".to_owned(),
            ));
        }
        return Ok(raw_1000);
    }
    if let Some(pct) = opt_f64(map, "opacityPct")? {
        if !pct.is_finite() || !(0.0..=100.0).contains(&pct) {
            return Err(CommandError::BadRequest(
                "`opacityPct` must be between 0 and 100".to_owned(),
            ));
        }
        let scaled = (pct * 1000.0).round().clamp(0.0, 100_000.0) as i32;
        return Ok(scaled);
    }
    Err(CommandError::BadRequest(
        "`image.opacity` requires `opacity1000` or `opacityPct`".to_owned(),
    ))
}

fn exec_image_opacity(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    reject_media_or_ole_picture_op(session, drawing_id)?;
    let opacity_pct_1000 = parse_opacity_pct_1000(map)?;
    let history_group = opt_u64(map, "historyGroup")?;
    let story = session.selection().story().clone();
    let mut opts = TransactionOptions::interactive();
    if let Some(group) = history_group {
        opts.history_group = Some(HistoryGroup::new(group));
    }
    session.transact_story(
        story,
        [TreeDocOp::SetDrawingOpacity {
            drawing_id,
            opacity_pct_1000,
        }],
        opts,
    )?;
    Ok((true, json!({ "opacity1000": opacity_pct_1000 })))
}

fn find_enclosing_paragraph(
    elem: &OoxmlElement,
    target: NodeId,
    cur_p: Option<NodeId>,
) -> Option<NodeId> {
    let next_p = if elem.is_wml("p") {
        Some(elem.id)
    } else {
        cur_p
    };
    if elem.id == target {
        return next_p;
    }
    for child in &elem.children {
        if let OoxmlNode::Element(ce) = child
            && let Some(found) = find_enclosing_paragraph(ce, target, next_p)
        {
            return Some(found);
        }
    }
    None
}

fn find_drawing_extent_width_pt(drawing: &OoxmlElement) -> Option<f64> {
    let mut stack = vec![drawing];
    while let Some(el) = stack.pop() {
        if el.local_name.as_ref() == "extent"
            && let Some(cx) = el
                .attr(&XmlNamespace::None, "cx")
                .and_then(|s| s.parse::<f64>().ok())
            && cx > 0.0
        {
            return Some(cx / EMU_PER_PT);
        }
        for child in &el.children {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce);
            }
        }
    }
    None
}

fn compute_replace_resize_emu(
    session: &EditorSession,
    story: &StoryScope,
    drawing_id: NodeId,
    bytes: &[u8],
    content_type: &str,
) -> Option<(i64, i64)> {
    let (nw_pt, nh_pt) = probe_image_natural_size_pt(bytes, Some(content_type))?;
    let part = story_part(session.package(), story);
    let enclosing_para_id = part.and_then(|p| find_enclosing_paragraph(&p.root, drawing_id, None));
    let current_w_pt = part
        .and_then(|p| find_element_in_part(p, drawing_id))
        .and_then(find_drawing_extent_width_pt);
    let bounds = resolve_section_content_size_pt(session.package(), enclosing_para_id);
    let target_w_pt = current_w_pt
        .filter(|w| w.is_finite() && *w > 0.0)
        .unwrap_or(bounds.column_width_pt)
        .min(bounds.column_width_pt);
    let proportional_h_pt = if nw_pt > 0.0 {
        target_w_pt * (nh_pt / nw_pt)
    } else {
        target_w_pt
    };
    let (fit_w_pt, fit_h_pt) = fit_image_size_to_bounds_pt(
        target_w_pt,
        proportional_h_pt,
        target_w_pt,
        bounds.margin_height_pt,
        false,
    );
    Some((pt_to_clamped_emu(fit_w_pt), pt_to_clamped_emu(fit_h_pt)))
}

fn exec_image_replace(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    reject_media_or_ole_picture_op(session, drawing_id)?;
    let (bytes, inferred_mime) = read_image_payload(session, map)?;
    let content_type = opt_str(map, "contentType")?
        .map(ToOwned::to_owned)
        .or(inferred_mime)
        .unwrap_or_else(|| "image/png".to_owned());
    let preserve_size = opt_bool(map, "preserveSize")?.unwrap_or(false);
    let story = session.selection().story().clone();
    let resize_target = if preserve_size {
        None
    } else {
        compute_replace_resize_emu(session, &story, drawing_id, &bytes, &content_type)
    };
    let mut ops = vec![TreeDocOp::ReplaceDrawingResource {
        drawing_id,
        content_type,
        bytes,
    }];
    if let Some((width_emu, height_emu)) = resize_target {
        ops.push(TreeDocOp::CropDrawing {
            drawing_id,
            crop: DrawingCrop {
                left: 0,
                top: 0,
                right: 0,
                bottom: 0,
            },
        });
        ops.push(TreeDocOp::ResizeDrawing {
            drawing_id,
            width_emu,
            height_emu,
        });
    }
    session.transact_story(story, ops, TransactionOptions::interactive())?;
    Ok((true, json!({ "drawingId": drawing_id.0 })))
}

fn exec_image_metadata(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let name = opt_str(map, "name")?.map(ToOwned::to_owned);
    let alt_text = parse_double_opt_str(map, "altText")?;
    let title = parse_double_opt_str(map, "title")?;
    let decorative = opt_bool(map, "decorative")?;
    let raw_link = parse_double_opt_str(map, "hyperlink")?;
    let hyperlink = match raw_link {
        None => None,
        Some(None) => Some(None),
        Some(Some(u)) => {
            let safe = sanitize_hyperlink_url(&u).ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                    "unsafe drawing hyperlink URL rejected: `{u}`"
                )))
            })?;
            Some(Some(safe))
        }
    };
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::SetDrawingMetadata {
            drawing_id,
            name,
            alt_text,
            title,
            hyperlink,
            decorative,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

fn exec_image_transform(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let rotation_60k = opt_i32(map, "rotation60k")?;
    let flip_h = opt_bool(map, "flipH")?;
    let flip_v = opt_bool(map, "flipV")?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::TransformDrawing {
            drawing_id,
            rotation_60k,
            flip_h,
            flip_v,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({})))
}

const ASVG_NS_URI: &str = "http://schemas.microsoft.com/office/drawing/2016/SVG/main";

fn opt_i16(map: &serde_json::Map<String, Value>, key: &str) -> Result<Option<i16>, CommandError> {
    let Some(val) = opt_i64(map, key)? else {
        return Ok(None);
    };
    i16::try_from(val)
        .map(Some)
        .map_err(|_| CommandError::BadRequest(format!("`{key}` value {val} out of i16 range")))
}

fn parse_effects_from_map(
    mut base: rocx_contracts::ImageEffectsSpec,
    map: &serde_json::Map<String, Value>,
) -> Result<rocx_contracts::ImageEffectsSpec, CommandError> {
    if opt_bool(map, "reset")? == Some(true) {
        return Ok(rocx_contracts::ImageEffectsSpec::default());
    }
    if let Some(mode_raw) = opt_str(map, "colorMode")? {
        base.color_mode = ImageColorMode::from_id_str(mode_raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unknown image colorMode `{mode_raw}`"))
        })?;
    }
    if let Some(v) = opt_i16(map, "brightness")? {
        base.brightness = v;
    }
    if let Some(v) = opt_i16(map, "contrast")? {
        base.contrast = v;
    }
    if let Some(v) = opt_i16(map, "saturation")? {
        base.saturation = v;
    }
    if let Some(g) = opt_f64(map, "gamma")? {
        if !g.is_finite() {
            return Err(CommandError::BadRequest(
                "`gamma` must be finite".to_owned(),
            ));
        }
        base.gamma = g as f32;
    }
    if let Some(v) = opt_i16(map, "redOffset")? {
        base.red_offset = v;
    }
    if let Some(v) = opt_i16(map, "greenOffset")? {
        base.green_offset = v;
    }
    if let Some(v) = opt_i16(map, "blueOffset")? {
        base.blue_offset = v;
    }
    if let Some(raw_t) = opt_i64(map, "bilevelThreshold")? {
        base.bilevel_threshold = u8::try_from(raw_t).map_err(|_| {
            CommandError::BadRequest(format!("`bilevelThreshold` {raw_t} must be in 0..=255"))
        })?;
    }
    base.validate()
        .map_err(|e| CommandError::BadRequest(e.to_string()))?;
    Ok(base)
}

fn exec_image_effects(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    reject_media_or_ole_picture_op(session, drawing_id)?;
    let story = session.selection().story().clone();
    let current = story_part(session.package(), &story)
        .and_then(|part| find_element_in_part(part, drawing_id))
        .map(read_drawing_effects)
        .unwrap_or_default();
    let effects = parse_effects_from_map(current, map)?;
    let history_group = opt_u64(map, "historyGroup")?;
    let mut opts = TransactionOptions::interactive();
    if let Some(group) = history_group {
        opts.history_group = Some(HistoryGroup::new(group));
    }
    session.transact_story(
        story,
        [TreeDocOp::SetDrawingEffects {
            drawing_id,
            effects,
        }],
        opts,
    )?;
    Ok((
        true,
        json!({
            "drawingId": drawing_id.0,
            "colorMode": effects.color_mode.as_id_str(),
            "isIdentity": effects.is_identity(),
        }),
    ))
}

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

fn looks_like_svg_payload(target_path: &str, content_type: Option<&str>, bytes: &[u8]) -> bool {
    if target_path.to_ascii_lowercase().ends_with(".svg")
        || content_type.is_some_and(|ct| ct.eq_ignore_ascii_case("image/svg+xml"))
    {
        return true;
    }
    let slice = &bytes[..bytes.len().min(2048)];
    let Ok(text) = std::str::from_utf8(slice) else {
        return false;
    };
    let trimmed = text.trim_start_matches(['\u{FEFF}', ' ', '\t', '\r', '\n']);
    trimmed.starts_with("<svg") || (trimmed.starts_with("<?xml") && trimmed.contains("<svg"))
}

fn inspect_drawing_blip_and_geom(
    drawing: &OoxmlElement,
) -> (Option<String>, bool, f64, f64, CropRectFraction) {
    let mut embed_rid = None;
    let mut has_svg_blip = false;
    let mut cx_emu = None;
    let mut cy_emu = None;
    let mut xfrm_cx = None;
    let mut xfrm_cy = None;
    let mut crop = CropRectFraction::default();

    let mut stack = vec![drawing];
    while let Some(el) = stack.pop() {
        match el.local_name.as_ref() {
            "blip" if el.namespace == XmlNamespace::DrawingMl => {
                if embed_rid.is_none() {
                    embed_rid = el.attr(&XmlNamespace::Rels, "embed").map(ToOwned::to_owned);
                }
            }
            "svgBlip" if el.namespace.as_str() == ASVG_NS_URI => {
                has_svg_blip = true;
            }
            "extent" if cx_emu.is_none() => {
                cx_emu = el
                    .attr(&XmlNamespace::None, "cx")
                    .and_then(|s| s.parse::<i64>().ok());
                cy_emu = el
                    .attr(&XmlNamespace::None, "cy")
                    .and_then(|s| s.parse::<i64>().ok());
            }
            "ext" if el.namespace == XmlNamespace::DrawingMl && xfrm_cx.is_none() => {
                xfrm_cx = el
                    .attr(&XmlNamespace::None, "cx")
                    .and_then(|s| s.parse::<i64>().ok());
                xfrm_cy = el
                    .attr(&XmlNamespace::None, "cy")
                    .and_then(|s| s.parse::<i64>().ok());
            }
            "srcRect" if el.namespace == XmlNamespace::DrawingMl => {
                let pct = |k: &str| {
                    el.attr(&XmlNamespace::None, k)
                        .and_then(|s| s.parse::<f64>().ok())
                        .map_or(0.0, |v| (v / 100_000.0).clamp(0.0, 0.99))
                };
                crop = CropRectFraction {
                    left: pct("l"),
                    top: pct("t"),
                    right: pct("r"),
                    bottom: pct("b"),
                };
            }
            _ => {}
        }
        for child in el.children.iter().rev() {
            if let Some(ce) = child.as_element() {
                stack.push(ce);
            }
        }
    }
    let w_pt = cx_emu
        .or(xfrm_cx)
        .filter(|&v| v > 0)
        .map_or(0.0, |v| v as f64 / EMU_PER_PT);
    let h_pt = cy_emu
        .or(xfrm_cy)
        .filter(|&v| v > 0)
        .map_or(0.0, |v| v as f64 / EMU_PER_PT);
    (embed_rid, has_svg_blip, w_pt, h_pt, crop)
}

fn collect_part_drawings(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.kind == NodeKind::Drawing {
        out.push(elem.id);
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_part_drawings(ce, out);
        }
    }
}

fn is_document_story_part(part: &OoxmlPart) -> bool {
    let name = part.part_id.as_str();
    !name.ends_with(".rels")
        && (part.root.kind == NodeKind::Document
            || (part.root.namespace == XmlNamespace::Wml
                && matches!(
                    part.root.local_name.as_ref(),
                    "hdr" | "ftr" | "footnotes" | "endnotes"
                )))
}

fn collect_compress_candidates(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    target_drawing: Option<NodeId>,
    apply_to_all: bool,
    filter_uneditable: bool,
) -> Result<Vec<(PartId, NodeId)>, CommandError> {
    if !apply_to_all {
        let Some(did) = target_drawing else {
            return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
                "no drawing selected".to_owned(),
            )));
        };
        let Some((part_id, part)) = story_part_and_id(pkg, story) else {
            return Err(CommandError::Rejected(StoreRejection::NodeNotFound));
        };
        if find_element_in_part(part, did).is_none() {
            return Err(CommandError::Rejected(StoreRejection::NodeNotFound));
        }
        if filter_uneditable {
            let idx = PartIndex::build(part);
            if !is_drawing_editable(pkg, &part_id, &idx, did) {
                return Ok(Vec::new());
            }
        }
        return Ok(vec![(part_id, did)]);
    }

    let mut candidates = Vec::new();
    for (part_id, part) in pkg.parts() {
        if !is_document_story_part(part) {
            continue;
        }
        let mut ids = Vec::new();
        collect_part_drawings(&part.root, &mut ids);
        if ids.is_empty() {
            continue;
        }
        let idx = filter_uneditable.then(|| PartIndex::build(part));
        for id in ids {
            if let Some(elem) = find_element_in_part(part, id)
                && read_embedded_object_summary(pkg, part_id, elem, None).is_some()
            {
                continue;
            }
            if let Some(ref part_idx) = idx
                && !is_drawing_editable(pkg, part_id, part_idx, id)
            {
                continue;
            }
            candidates.push((part_id.clone(), id));
        }
    }
    Ok(candidates)
}

fn plan_single_drawing_compression(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    drawing_id: NodeId,
    plan_opts: ImageCompressPlanOptions,
    preview: &mut ImageCompressPreview,
) -> Result<Option<CompressedImageTarget>, CommandError> {
    let Some(part) = pkg.part(part_id) else {
        return Ok(None);
    };
    let Some(drawing) = find_element_in_part(part, drawing_id) else {
        return Ok(None);
    };
    let (embed_rid_opt, has_svg_blip, w_pt, h_pt, crop) = inspect_drawing_blip_and_geom(drawing);
    if has_svg_blip {
        preview.skipped_svg_count += 1;
        return Ok(None);
    }
    let Some(rel_id) = embed_rid_opt else {
        return Ok(None);
    };
    let Some(rel) = pkg.relationships().find_by_id(Some(part_id), &rel_id) else {
        return Ok(None);
    };
    if rel.target_mode != TargetMode::Internal {
        return Ok(None);
    }
    let Some(target_media) = &rel.resolved_target else {
        return Ok(None);
    };
    let Some(raw_bytes) = pkg.raw_part(target_media) else {
        return Ok(None);
    };
    let media_ct = pkg.content_types().resolve(target_media.as_str());
    if looks_like_svg_payload(target_media.as_str(), media_ct, raw_bytes) {
        preview.skipped_svg_count += 1;
        return Ok(None);
    }

    let img_opts = ImageCompressionOptions {
        target_ppi: plan_opts.effective_target_ppi(),
        jpeg_quality: plan_opts.jpeg_quality,
        jxl_quality: plan_opts.jxl_quality,
        format: plan_opts.format,
        display_width_pt: w_pt,
        display_height_pt: h_pt,
        crop,
        delete_cropped_areas: plan_opts.delete_cropped_areas,
    };
    let res = match compress_raster_image(raw_bytes, &img_opts) {
        Ok(r) => r,
        Err(PaintError::UnsupportedImageFormat(_)) => {
            preview.skipped_unshrunk_count += 1;
            return Ok(None);
        }
        Err(err) => return Err(CommandError::BadRequest(err.to_string())),
    };
    if res.bytes.len() >= raw_bytes.len() {
        preview.skipped_unshrunk_count += 1;
        return Ok(None);
    }
    preview.target_count += 1;
    preview.original_bytes = preview.original_bytes.saturating_add(raw_bytes.len());
    preview.compressed_bytes = preview.compressed_bytes.saturating_add(res.bytes.len());
    Ok(Some(CompressedImageTarget {
        part_id: Some(part_id.clone()),
        drawing_id,
        content_type: res.content_type.to_owned(),
        bytes: res.bytes,
        reset_crop: res.crop_baked,
    }))
}

fn plan_image_compression(
    pkg: &OoxmlPackage,
    story: &StoryScope,
    target_drawing: Option<NodeId>,
    opts: ImageCompressPlanOptions,
    filter_uneditable: bool,
) -> Result<PlannedCompressionBatch, CommandError> {
    let candidates = collect_compress_candidates(
        pkg,
        story,
        target_drawing,
        opts.apply_to_all,
        filter_uneditable,
    )?;
    let mut targets = Vec::new();
    let mut preview = ImageCompressPreview::default();
    for (part_id, drawing_id) in candidates {
        if let Some(target) =
            plan_single_drawing_compression(pkg, &part_id, drawing_id, opts, &mut preview)?
        {
            targets.push(target);
        }
    }
    Ok(PlannedCompressionBatch { targets, preview })
}

/// Computes live byte-savings preview for [`ActiveDialog::CompressImage`](super) without mutating `session`.
pub fn preview_image_compression(
    session: &EditorSession,
    opts: ImageCompressPlanOptions,
) -> Result<ImageCompressPreview, CommandError> {
    let batch = plan_image_compression(
        session.package(),
        session.selection().story(),
        session.selection().selected_drawing(),
        opts,
        true,
    )?;
    Ok(batch.preview)
}

fn parse_compress_preset(raw: &str) -> Result<ImageCompressionPreset, CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "print220" | "print" | "220" => Ok(ImageCompressionPreset::Print220),
        "web150" | "web" | "150" => Ok(ImageCompressionPreset::Web150),
        "email96" | "email" | "96" => Ok(ImageCompressionPreset::Email96),
        "custom" => Ok(ImageCompressionPreset::Custom),
        _ => Err(CommandError::BadRequest(format!(
            "unknown image compression preset `{raw}`"
        ))),
    }
}

fn parse_compress_format(raw: &str) -> Result<ImageCompressionFormat, CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "auto" => Ok(ImageCompressionFormat::Auto),
        "jpeg" | "jpg" => Ok(ImageCompressionFormat::Jpeg),
        "png" => Ok(ImageCompressionFormat::Png),
        "jxl" | "jpegxl" | "jpeg-xl" | "jpeg_xl" => Ok(ImageCompressionFormat::Jxl),
        _ => Err(CommandError::BadRequest(format!(
            "unknown image compression format `{raw}`"
        ))),
    }
}

fn parse_compress_quality_param(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<u8>, CommandError> {
    match opt_i64(map, key)? {
        Some(q) => {
            let q8 = u8::try_from(q).map_err(|_| {
                CommandError::BadRequest(format!("`{key}` {q} must be in 10..=100"))
            })?;
            if !(10..=100).contains(&q8) {
                return Err(CommandError::BadRequest(format!(
                    "`{key}` {q8} must be in 10..=100"
                )));
            }
            Ok(Some(q8))
        }
        None => Ok(None),
    }
}

fn parse_compress_plan_options(
    map: &serde_json::Map<String, Value>,
) -> Result<ImageCompressPlanOptions, CommandError> {
    let raw_target_ppi = opt_i64(map, "targetPpi")?;
    let custom_ppi = match raw_target_ppi {
        Some(v) => {
            let ppi = u16::try_from(v).map_err(|_| {
                CommandError::BadRequest(format!("`targetPpi` {v} must be in 1..=2400"))
            })?;
            if !(1..=2400).contains(&ppi) {
                return Err(CommandError::BadRequest(format!(
                    "`targetPpi` {ppi} must be in 1..=2400"
                )));
            }
            Some(ppi)
        }
        None => None,
    };
    let preset = match opt_str(map, "preset")? {
        Some(raw) => parse_compress_preset(raw)?,
        None if custom_ppi.is_some() => ImageCompressionPreset::Custom,
        None => ImageCompressionPreset::Print220,
    };
    if preset == ImageCompressionPreset::Custom && custom_ppi.is_none() {
        return Err(CommandError::BadRequest(
            "`custom` compression preset requires `targetPpi`".to_owned(),
        ));
    }
    let quality_opt = parse_compress_quality_param(map, "quality")?;
    let jpeg_quality_opt = parse_compress_quality_param(map, "jpegQuality")?;
    let jxl_quality_opt = parse_compress_quality_param(map, "jxlQuality")?;
    let jxl_lossless = opt_bool(map, "jxlLossless")?.unwrap_or(false);
    if jxl_lossless && jxl_quality_opt.is_some_and(|q| q < 100) {
        return Err(CommandError::BadRequest(
            "`jxlLossless` conflicts with `jxlQuality` < 100".to_owned(),
        ));
    }
    let jpeg_quality = jpeg_quality_opt.or(quality_opt).unwrap_or(85);
    let jxl_quality = if jxl_lossless {
        Some(100)
    } else {
        jxl_quality_opt.or(quality_opt)
    };
    let format = match opt_str(map, "format")? {
        Some(raw) => parse_compress_format(raw)?,
        None => ImageCompressionFormat::Auto,
    };
    let delete_cropped_areas = opt_bool(map, "deleteCroppedAreas")?.unwrap_or(false);
    let apply_to_all = opt_bool(map, "applyToAll")?.unwrap_or(false);

    Ok(ImageCompressPlanOptions {
        preset,
        custom_ppi,
        jpeg_quality,
        jxl_quality,
        format,
        delete_cropped_areas,
        apply_to_all,
    })
}

fn exec_image_compress(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let opts = parse_compress_plan_options(map)?;
    let target_drawing = if opts.apply_to_all {
        opt_node_id(map, "drawingId")?.or_else(|| session.selection().selected_drawing())
    } else {
        let drawing_id = resolve_target_drawing_id(session, map)?;
        reject_media_or_ole_picture_op(session, drawing_id)?;
        Some(drawing_id)
    };
    let story = session.selection().story().clone();
    let batch = plan_image_compression(
        session.package(),
        &story,
        target_drawing,
        opts,
        opts.apply_to_all,
    )?;
    if batch.targets.is_empty() {
        return Ok((
            false,
            json!({
                "compressedCount": 0,
                "skippedSvgCount": batch.preview.skipped_svg_count,
                "skippedUnshrunkCount": batch.preview.skipped_unshrunk_count,
                "originalBytes": 0,
                "compressedBytes": 0,
                "savedBytes": 0,
            }),
        ));
    }

    session.transact_story(
        story,
        [TreeDocOp::CompressDrawingImages {
            targets: batch.targets,
        }],
        TransactionOptions::interactive(),
    )?;
    let p = batch.preview;
    Ok((
        true,
        json!({
            "compressedCount": p.target_count,
            "skippedSvgCount": p.skipped_svg_count,
            "skippedUnshrunkCount": p.skipped_unshrunk_count,
            "originalBytes": p.original_bytes,
            "compressedBytes": p.compressed_bytes,
            "savedBytes": p.saved_bytes(),
        }),
    ))
}

fn parse_shape_preset_arg(raw: &str) -> Result<ShapePresetKind, CommandError> {
    ShapePresetKind::from_prst_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unknown shape preset: {raw}")))
}

fn parse_shape_dash_arg(raw: &str) -> Result<ShapeStrokeDash, CommandError> {
    ShapeStrokeDash::from_prst_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unknown shape strokeDash: {raw}")))
}

fn parse_vertical_anchor_arg(raw: &str) -> Result<ShapeVerticalAnchor, CommandError> {
    match raw {
        "t" | "top" => Ok(ShapeVerticalAnchor::Top),
        "ctr" | "center" | "middle" => Ok(ShapeVerticalAnchor::Center),
        "b" | "bottom" => Ok(ShapeVerticalAnchor::Bottom),
        _ => Err(CommandError::BadRequest(format!(
            "unknown verticalAnchor: {raw}"
        ))),
    }
}

fn normalize_shape_hex(raw: &str) -> Result<String, CommandError> {
    let trimmed = raw.trim().trim_start_matches('#');
    if trimmed.len() != 6 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(CommandError::BadRequest(format!(
            "invalid 6-digit hex color: {raw}"
        )));
    }
    Ok(trimmed.to_ascii_uppercase())
}

fn parse_opt_hex_patch(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<String>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(normalize_shape_hex(s)?))),
        Some(_) => Err(CommandError::BadRequest(format!(
            "{key} must be a 6-digit hex color string or null"
        ))),
    }
}

fn parse_opt_text_insets(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<ShapeTextInsets>, CommandError> {
    let Some(val) = map.get("textInsets") else {
        return Ok(None);
    };
    let obj = val
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("textInsets must be an object".to_owned()))?;
    reject_unknown_keys(obj, &["leftEmu", "topEmu", "rightEmu", "bottomEmu"])?;
    let def = ShapeTextInsets::default();
    Ok(Some(ShapeTextInsets {
        left_emu: opt_i64(obj, "leftEmu")?.unwrap_or(def.left_emu),
        top_emu: opt_i64(obj, "topEmu")?.unwrap_or(def.top_emu),
        right_emu: opt_i64(obj, "rightEmu")?.unwrap_or(def.right_emu),
        bottom_emu: opt_i64(obj, "bottomEmu")?.unwrap_or(def.bottom_emu),
    }))
}

fn shape_summary_to_json(summary: &ShapeSummary) -> Value {
    let anchor_str = match summary.vertical_anchor {
        ShapeVerticalAnchor::Top => "t",
        ShapeVerticalAnchor::Center => "ctr",
        ShapeVerticalAnchor::Bottom => "b",
    };
    json!({
        "drawingId": summary.drawing_id.0,
        "preset": summary.preset.map(|p| p.as_prst_str()),
        "fillHex": summary.fill_hex,
        "strokeHex": summary.stroke_hex,
        "strokeWidthEmu": summary.stroke_width_emu,
        "strokeDash": summary.stroke_dash.as_prst_str(),
        "isTextbox": summary.is_textbox,
        "verticalAnchor": anchor_str,
        "textInsets": {
            "leftEmu": summary.text_insets.left_emu,
            "topEmu": summary.text_insets.top_emu,
            "rightEmu": summary.text_insets.right_emu,
            "bottomEmu": summary.text_insets.bottom_emu,
        },
        "linkedTxbxId": summary.linked_txbx_id,
        "linkedTxbxSeq": summary.linked_txbx_seq,
        "bodyText": summary.body_text,
    })
}

fn read_shape_summary_json(
    session: &EditorSession,
    drawing_id: NodeId,
) -> Result<Value, CommandError> {
    let story = session.selection().story();
    let (part_id, _) = story_part_and_id(session.package(), story).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let summary = read_shape_summary(session.package(), &part_id, drawing_id).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected drawing is not a shape".to_owned(),
        ))
    })?;
    Ok(shape_summary_to_json(&summary))
}

fn parse_line_end_arg(raw: &str) -> Result<String, CommandError> {
    if matches!(
        raw,
        "none" | "triangle" | "stealth" | "diamond" | "oval" | "arrow"
    ) {
        Ok(raw.to_owned())
    } else {
        Err(CommandError::BadRequest(format!(
            "unsupported line end arrow `{raw}`"
        )))
    }
}

fn parse_shape_insert_spec(
    map: &serde_json::Map<String, Value>,
    default_textbox: bool,
) -> Result<ShapeInsertSpec, CommandError> {
    let preset = match opt_str(map, "preset")? {
        Some(raw) => parse_shape_preset_arg(raw)?,
        None => ShapePresetKind::Rect,
    };
    let is_textbox = opt_bool(map, "isTextbox")?.unwrap_or(default_textbox);
    let default_h = if is_textbox { 457_200 } else { 914_400 };
    let width_emu = opt_i64(map, "widthEmu")?.unwrap_or(1_828_800);
    let height_emu = opt_i64(map, "heightEmu")?.unwrap_or(default_h);
    let default_name = if is_textbox { "Text Box" } else { "Shape" };
    let name = opt_str(map, "name")?.unwrap_or(default_name).to_owned();
    if !is_xml_safe(&name) {
        return Err(CommandError::BadRequest("invalid shape name".to_owned()));
    }
    let alt_text = opt_str(map, "altText")?.map(ToOwned::to_owned);
    if let Some(alt) = alt_text.as_deref()
        && !is_xml_safe(alt)
    {
        return Err(CommandError::BadRequest("invalid shape altText".to_owned()));
    }
    let default_fill = if is_textbox { "FFFFFF" } else { "4F81BD" };
    let default_stroke = if is_textbox { "000000" } else { "2F5597" };
    let fill_hex = match parse_opt_hex_patch(map, "fillHex")? {
        None => Some(default_fill.to_owned()),
        Some(v) => v,
    };
    let stroke_hex = match parse_opt_hex_patch(map, "strokeHex")? {
        None => Some(default_stroke.to_owned()),
        Some(v) => v,
    };
    let stroke_width_emu =
        opt_i64(map, "strokeWidthEmu")?.unwrap_or(if is_textbox { 9_525 } else { 12_700 });
    let stroke_dash = match opt_str(map, "strokeDash")? {
        Some(raw) => parse_shape_dash_arg(raw)?,
        None => ShapeStrokeDash::Solid,
    };
    let text_arg = opt_str(map, "text")?.or(opt_str(map, "bodyText")?);
    let body_text = if is_textbox {
        Some(text_arg.unwrap_or("").to_owned())
    } else {
        text_arg.map(ToOwned::to_owned)
    };
    let vertical_anchor = match opt_str(map, "verticalAnchor")? {
        Some(raw) => parse_vertical_anchor_arg(raw)?,
        None => ShapeVerticalAnchor::Top,
    };
    let text_insets = parse_opt_text_insets(map)?;
    let head_end = opt_str(map, "headEnd")?
        .map(parse_line_end_arg)
        .transpose()?;
    let tail_end = opt_str(map, "tailEnd")?
        .map(parse_line_end_arg)
        .transpose()?;
    Ok(ShapeInsertSpec {
        preset,
        width_emu,
        height_emu,
        name,
        alt_text,
        fill_hex,
        stroke_hex,
        stroke_width_emu,
        stroke_dash,
        is_textbox,
        body_text,
        vertical_anchor,
        text_insets,
        head_end,
        tail_end,
    })
}

fn exec_insert_shape_inner(
    session: &mut EditorSession,
    params: &Value,
    default_textbox: bool,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "preset",
            "widthEmu",
            "heightEmu",
            "name",
            "altText",
            "fillHex",
            "strokeHex",
            "strokeWidthEmu",
            "strokeDash",
            "isTextbox",
            "text",
            "bodyText",
            "verticalAnchor",
            "textInsets",
            "paragraphId",
            "offset",
            "anchor",
            "headEnd",
            "tailEnd",
        ],
    )?;
    let spec = parse_shape_insert_spec(map, default_textbox)?;
    let anchor = parse_optional_drawing_anchor(map.get("anchor"))?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertShape {
            paragraph_id,
            offset,
            spec,
            anchor,
        }],
        TransactionOptions::interactive(),
    )?;
    let drawing_id =
        story_part(session.package(), &story).and_then(|part| {
            change.created_nodes.iter().copied().find(|&id| {
                find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Drawing)
            })
        });
    if let Some(id) = drawing_id {
        session
            .selection_mut_direct()
            .set_selected_drawing(Some(id));
        return Ok((true, read_shape_summary_json(session, id)?));
    }
    Ok((true, json!({ "drawingId": Value::Null })))
}

fn exec_insert_shape(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_insert_shape_inner(session, params, false)
}

fn exec_insert_textbox(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_insert_shape_inner(session, params, true)
}

fn exec_shape_style(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "drawingId",
            "preset",
            "fillHex",
            "strokeHex",
            "strokeWidthEmu",
            "strokeDash",
            "verticalAnchor",
            "textInsets",
            "text",
            "bodyText",
        ],
    )?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let update = ShapeUpdateSpec {
        preset: opt_str(map, "preset")?
            .map(parse_shape_preset_arg)
            .transpose()?,
        fill_hex: parse_opt_hex_patch(map, "fillHex")?,
        stroke_hex: parse_opt_hex_patch(map, "strokeHex")?,
        stroke_width_emu: opt_i64(map, "strokeWidthEmu")?,
        stroke_dash: opt_str(map, "strokeDash")?
            .map(parse_shape_dash_arg)
            .transpose()?,
        vertical_anchor: opt_str(map, "verticalAnchor")?
            .map(parse_vertical_anchor_arg)
            .transpose()?,
        text_insets: parse_opt_text_insets(map)?,
        body_text: opt_str(map, "text")?
            .or(opt_str(map, "bodyText")?)
            .map(ToOwned::to_owned),
    };
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::UpdateShapeStyle { drawing_id, update }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_shape_summary_json(session, drawing_id)?))
}

fn exec_shape_set_text(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId", "text"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let text = req_str(map, "text")?;
    let update = ShapeUpdateSpec {
        body_text: Some(text.to_owned()),
        ..ShapeUpdateSpec::default()
    };
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::UpdateShapeStyle { drawing_id, update }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_shape_summary_json(session, drawing_id)?))
}

fn exec_shape_link_textbox(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["sourceDrawingId", "targetDrawingId"])?;
    let source_drawing_id = opt_node_id(map, "sourceDrawingId")?
        .ok_or_else(|| CommandError::BadRequest("missing sourceDrawingId".to_owned()))?;
    let target_drawing_id = opt_node_id(map, "targetDrawingId")?
        .ok_or_else(|| CommandError::BadRequest("missing targetDrawingId".to_owned()))?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::LinkTextBoxes {
            source_drawing_id,
            target_drawing_id,
        }],
        TransactionOptions::interactive(),
    )?;
    let src = read_shape_summary_json(session, source_drawing_id)?;
    let dst = read_shape_summary_json(session, target_drawing_id)?;
    Ok((
        true,
        json!({
            "source": src,
            "target": dst,
        }),
    ))
}

fn exec_shape_unlink_textbox(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let story = session.selection().story().clone();
    session.transact_story(
        story,
        [TreeDocOp::UnlinkTextBox { drawing_id }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_shape_summary_json(session, drawing_id)?))
}

fn exec_shape_inspect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    Ok((false, read_shape_summary_json(session, drawing_id)?))
}

fn parse_smartart_layout_arg(raw: &str) -> Result<SmartArtLayoutKind, CommandError> {
    SmartArtLayoutKind::from_id_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unknown SmartArt layout `{raw}`")))
}

fn parse_smartart_palette_arg(raw: &str) -> Result<SmartArtColorPalette, CommandError> {
    SmartArtColorPalette::from_id_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unknown SmartArt color palette `{raw}`")))
}

fn parse_smartart_node_value(
    val: &Value,
    depth: usize,
    auto_seq: &mut usize,
) -> Result<SmartArtNode, CommandError> {
    if depth > MAX_SMARTART_DEPTH + 1 {
        return Err(CommandError::Rejected(StoreRejection::InvalidArgs(
            format!("SmartArt hierarchy depth exceeds maximum {MAX_SMARTART_DEPTH}"),
        )));
    }
    let obj = val.as_object().ok_or_else(|| {
        CommandError::BadRequest("SmartArt node must be a JSON object".to_owned())
    })?;
    reject_unknown_keys(obj, &["id", "label", "role", "children"])?;
    let id = match opt_str(obj, "id")? {
        Some(raw) if !raw.trim().is_empty() => raw.to_owned(),
        _ => {
            *auto_seq += 1;
            format!("n{}", *auto_seq)
        }
    };
    let label = opt_str(obj, "label")?.unwrap_or("").to_owned();
    let role = match opt_str(obj, "role")? {
        None => SmartArtNodeRole::Subordinate,
        Some(raw) => SmartArtNodeRole::from_role_str(raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unknown SmartArt node role `{raw}`"))
        })?,
    };
    let children = match obj.get("children") {
        None | Some(Value::Null) => Vec::new(),
        Some(Value::Array(arr)) => {
            let mut parsed = Vec::with_capacity(arr.len());
            for child in arr {
                parsed.push(parse_smartart_node_value(child, depth + 1, auto_seq)?);
            }
            parsed
        }
        Some(_) => {
            return Err(CommandError::BadRequest(
                "SmartArt node `children` must be an array".to_owned(),
            ));
        }
    };
    Ok(SmartArtNode {
        id,
        label,
        role,
        children,
    })
}

fn parse_smartart_nodes_array(val: &Value) -> Result<Vec<SmartArtNode>, CommandError> {
    let arr = val
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("SmartArt `nodes` must be an array".to_owned()))?;
    let mut auto_seq = 0usize;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(parse_smartart_node_value(item, 1, &mut auto_seq)?);
    }
    Ok(out)
}

fn smartart_node_to_json(node: &SmartArtNode) -> Value {
    let children: Vec<Value> = node.children.iter().map(smartart_node_to_json).collect();
    if node.role == SmartArtNodeRole::Assistant {
        json!({
            "id": node.id,
            "label": node.label,
            "role": "assistant",
            "children": children,
        })
    } else {
        json!({
            "id": node.id,
            "label": node.label,
            "children": children,
        })
    }
}

fn smartart_spec_to_json(drawing_id: NodeId, spec: &SmartArtSpec) -> Value {
    let nodes: Vec<Value> = spec.nodes.iter().map(smartart_node_to_json).collect();
    json!({
        "drawingId": drawing_id.0,
        "layout": spec.layout.as_id_str(),
        "palette": spec.palette.as_id_str(),
        "widthEmu": spec.width_emu,
        "heightEmu": spec.height_emu,
        "nodes": nodes,
    })
}

fn read_smartart_summary_json(
    session: &EditorSession,
    drawing_id: NodeId,
) -> Result<Value, CommandError> {
    let story = session.selection().story();
    let (part_id, _) = story_part_and_id(session.package(), story).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let spec = read_smartart_spec(session.package(), &part_id, drawing_id).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected drawing is not a SmartArt diagram".to_owned(),
        ))
    })?;
    Ok(smartart_spec_to_json(drawing_id, &spec))
}

fn exec_insert_smartart(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "layout",
            "palette",
            "widthEmu",
            "heightEmu",
            "nodes",
            "paragraphId",
            "offset",
            "anchor",
            "headEnd",
            "tailEnd",
        ],
    )?;
    let defaults = SmartArtSpec::default();
    let layout = match opt_str(map, "layout")? {
        Some(raw) => parse_smartart_layout_arg(raw)?,
        None => defaults.layout,
    };
    let palette = match opt_str(map, "palette")? {
        Some(raw) => parse_smartart_palette_arg(raw)?,
        None => defaults.palette,
    };
    let width_emu = opt_i64(map, "widthEmu")?.unwrap_or(defaults.width_emu);
    let height_emu = opt_i64(map, "heightEmu")?.unwrap_or(defaults.height_emu);
    let nodes = match map.get("nodes") {
        None | Some(Value::Null) => defaults.nodes,
        Some(val) => parse_smartart_nodes_array(val)?,
    };
    let spec = SmartArtSpec {
        layout,
        palette,
        width_emu,
        height_emu,
        nodes,
    };
    let anchor = parse_optional_drawing_anchor(map.get("anchor"))?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertSmartArt {
            paragraph_id,
            offset,
            spec,
            anchor,
        }],
        TransactionOptions::interactive(),
    )?;
    let drawing_id =
        story_part(session.package(), &story).and_then(|part| {
            change.created_nodes.iter().copied().find(|&id| {
                find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Drawing)
            })
        });
    if let Some(id) = drawing_id {
        session
            .selection_mut_direct()
            .set_selected_drawing(Some(id));
        return Ok((true, read_smartart_summary_json(session, id)?));
    }
    Ok((true, json!({ "drawingId": Value::Null })))
}

fn exec_smartart_update(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "drawingId",
            "layout",
            "palette",
            "widthEmu",
            "heightEmu",
            "nodes",
        ],
    )?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let story = session.selection().story().clone();
    let (part_id, _) = story_part_and_id(session.package(), &story).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let current = read_smartart_spec(session.package(), &part_id, drawing_id).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected drawing is not a SmartArt diagram".to_owned(),
        ))
    })?;
    let layout = match opt_str(map, "layout")? {
        Some(raw) => parse_smartart_layout_arg(raw)?,
        None => current.layout,
    };
    let palette = match opt_str(map, "palette")? {
        Some(raw) => parse_smartart_palette_arg(raw)?,
        None => current.palette,
    };
    let width_emu = opt_i64(map, "widthEmu")?.unwrap_or(current.width_emu);
    let height_emu = opt_i64(map, "heightEmu")?.unwrap_or(current.height_emu);
    let nodes = match map.get("nodes") {
        None | Some(Value::Null) => current.nodes,
        Some(val) => parse_smartart_nodes_array(val)?,
    };
    let spec = SmartArtSpec {
        layout,
        palette,
        width_emu,
        height_emu,
        nodes,
    };
    session.transact_story(
        story,
        [TreeDocOp::UpdateSmartArt { drawing_id, spec }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_smartart_summary_json(session, drawing_id)?))
}

fn exec_smartart_inspect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    Ok((false, read_smartart_summary_json(session, drawing_id)?))
}

fn chart_summary_to_json(drawing_id: NodeId, summary: &ChartSummary) -> Value {
    let series: Vec<Value> = summary
        .series
        .iter()
        .map(|s| {
            json!({
                "name": s.name,
                "categories": s.categories,
                "values": s.values,
                "xValues": s.x_values,
                "bubbleSizes": s.bubble_sizes,
            })
        })
        .collect();
    let axes: Vec<Value> = summary
        .axes
        .iter()
        .map(|a| {
            json!({
                "axId": a.ax_id,
                "kind": a.kind,
                "pos": a.pos,
                "min": a.min,
                "max": a.max,
                "reversed": a.reversed,
                "logBase": a.log_base,
                "title": a.title,
            })
        })
        .collect();
    json!({
        "drawingId": drawing_id.0,
        "chartPartId": summary.chart_part_id.as_str(),
        "isChartEx": summary.is_chart_ex,
        "plotKind": summary.plot_kind.map(ChartPlotKind::as_id_str),
        "title": summary.title,
        "legendVisible": summary.legend_visible,
        "legendPos": summary.legend_pos.map(ChartLegendPos::as_c_str),
        "hasExternalData": summary.has_external_data,
        "series": series,
        "axes": axes,
    })
}

fn resolve_chart_story_and_part(
    session: &EditorSession,
    drawing_id: NodeId,
) -> Result<(StoryScope, PartId), CommandError> {
    let pkg = session.package();
    let is_drawing_node = |part: &OoxmlPart| {
        find_element_in_part(part, drawing_id)
            .is_some_and(|e| e.kind == NodeKind::Drawing || e.is_wml("drawing"))
    };
    let mut scopes = Vec::with_capacity(6);
    scopes.push(session.selection().story().clone());
    scopes.push(StoryScope::Body);
    scopes.push(StoryScope::NotesPart {
        note_kind: NoteKind::Footnote,
    });
    scopes.push(StoryScope::NotesPart {
        note_kind: NoteKind::Endnote,
    });
    for rel in pkg.relationships().for_owner(Some(pkg.main_part_id())) {
        if rel.rel_type == rocx_store::REL_TYPE_HEADER
            || rel.rel_type == rocx_store::REL_TYPE_FOOTER
        {
            scopes.push(StoryScope::HeaderFooter {
                rel_id: rel.id.clone(),
            });
        }
    }
    let mut fallback_drawing: Option<(StoryScope, PartId)> = None;
    for scope in scopes {
        let Some((pid, part)) = story_part_and_id(pkg, &scope) else {
            continue;
        };
        if !is_drawing_node(part) {
            continue;
        }
        if read_chart_summary(pkg, &pid, drawing_id).is_some() {
            return Ok((scope, pid));
        }
        if fallback_drawing.is_none() {
            fallback_drawing = Some((scope, pid));
        }
    }
    fallback_drawing.ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "chart drawing not found in any story".to_owned(),
        ))
    })
}

fn read_chart_summary_json(
    session: &EditorSession,
    drawing_id: NodeId,
) -> Result<Value, CommandError> {
    let (_, part_id) = resolve_chart_story_and_part(session, drawing_id)?;
    let summary = read_chart_summary(session.package(), &part_id, drawing_id).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected drawing is not a chart".to_owned(),
        ))
    })?;
    Ok(chart_summary_to_json(drawing_id, &summary))
}

fn parse_opt_str_vec(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<String>>, CommandError> {
    let Some(val) = map.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let arr = val
        .as_array()
        .ok_or_else(|| CommandError::BadRequest(format!("`{key}` must be an array of strings")))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item.as_str().ok_or_else(|| {
            CommandError::BadRequest(format!("`{key}` elements must be strings"))
        })?;
        out.push(s.to_owned());
    }
    Ok(Some(out))
}

fn parse_opt_f64_vec(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<f64>>, CommandError> {
    let Some(val) = map.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let arr = val
        .as_array()
        .ok_or_else(|| CommandError::BadRequest(format!("`{key}` must be an array of numbers")))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let n = item
            .as_f64()
            .filter(|v| v.is_finite())
            .ok_or_else(|| CommandError::BadRequest(format!("`{key}` elements must be finite numbers")))?;
        out.push(n);
    }
    Ok(Some(out))
}

fn parse_double_opt_f64(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Option<f64>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite())
            .map(|n| Some(Some(n)))
            .ok_or_else(|| CommandError::BadRequest(format!("`{key}` must be a finite number or null"))),
    }
}

fn exec_chart_inspect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    Ok((false, read_chart_summary_json(session, drawing_id)?))
}

fn exec_chart_update_series(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "drawingId",
            "seriesIndex",
            "name",
            "categories",
            "values",
            "xValues",
            "bubbleSizes",
        ],
    )?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let series_index = opt_usize(map, "seriesIndex")?.unwrap_or(0);
    let update = ChartSeriesUpdate {
        series_index,
        name: opt_str(map, "name")?.map(str::to_owned),
        categories: parse_opt_str_vec(map, "categories")?,
        values: parse_opt_f64_vec(map, "values")?,
        x_values: parse_opt_f64_vec(map, "xValues")?,
        bubble_sizes: parse_opt_f64_vec(map, "bubbleSizes")?,
    };
    let (story, _) = resolve_chart_story_and_part(session, drawing_id)?;
    session.transact_story(
        story,
        [TreeDocOp::UpdateChartSeries { drawing_id, update }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_chart_summary_json(session, drawing_id)?))
}

fn exec_chart_set_title(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId", "title"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let title = match parse_double_opt_str(map, "title")? {
        None => {
            return Err(CommandError::BadRequest(
                "missing `title` (string or null)".to_owned(),
            ));
        }
        Some(inner) => inner,
    };
    let (story, _) = resolve_chart_story_and_part(session, drawing_id)?;
    session.transact_story(
        story,
        [TreeDocOp::SetChartTitle { drawing_id, title }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_chart_summary_json(session, drawing_id)?))
}

fn exec_chart_set_type(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId", "type"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let raw_type = req_str(map, "type")?;
    let kind = ChartPlotKind::from_id_str(raw_type).ok_or_else(|| {
        CommandError::BadRequest(format!("unsupported chart type `{raw_type}`"))
    })?;
    let (story, _) = resolve_chart_story_and_part(session, drawing_id)?;
    session.transact_story(
        story,
        [TreeDocOp::SetChartType { drawing_id, kind }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_chart_summary_json(session, drawing_id)?))
}

fn exec_chart_set_legend(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId", "visible", "pos"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let pos = match opt_str(map, "pos")? {
        Some(raw) => Some(ChartLegendPos::from_id_str(raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unknown chart legend position `{raw}`"))
        })?),
        None => None,
    };
    let visible = match opt_bool(map, "visible")? {
        Some(v) => v,
        None if pos.is_some() => true,
        None => {
            return Err(CommandError::BadRequest(
                "chart.setLegend requires `visible` or `pos`".to_owned(),
            ));
        }
    };
    let (story, _) = resolve_chart_story_and_part(session, drawing_id)?;
    session.transact_story(
        story,
        [TreeDocOp::SetChartLegend {
            drawing_id,
            visible,
            pos,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_chart_summary_json(session, drawing_id)?))
}

fn exec_chart_set_axis_bounds(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "drawingId",
            "target",
            "axId",
            "min",
            "max",
            "reversed",
            "logBase",
            "title",
        ],
    )?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let target = if let Some(ax_id) = opt_u64(map, "axId")? {
        ChartAxisTarget::ByAxId(ax_id)
    } else {
        match opt_str(map, "target")? {
            None | Some("primaryValue") => ChartAxisTarget::PrimaryValue,
            Some("secondaryValue") => ChartAxisTarget::SecondaryValue,
            Some("primaryCategory") => ChartAxisTarget::PrimaryCategory,
            Some("secondaryCategory") => ChartAxisTarget::SecondaryCategory,
            Some(other) => {
                return Err(CommandError::BadRequest(format!(
                    "unknown chart axis target `{other}`"
                )));
            }
        }
    };
    let update = ChartAxisBoundsUpdate {
        target,
        min: parse_double_opt_f64(map, "min")?,
        max: parse_double_opt_f64(map, "max")?,
        reversed: opt_bool(map, "reversed")?,
        log_base: parse_double_opt_f64(map, "logBase")?,
        title: parse_double_opt_str(map, "title")?,
    };
    let (story, _) = resolve_chart_story_and_part(session, drawing_id)?;
    session.transact_story(
        story,
        [TreeDocOp::SetChartAxisBounds { drawing_id, update }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_chart_summary_json(session, drawing_id)?))
}

fn parse_barcode_symbology_arg(raw: &str) -> Result<BarcodeSymbology, CommandError> {
    parse_symbology_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unsupported barcode symbology `{raw}`")))
}

fn parse_barcode_ec_arg(raw: &str) -> Result<QrErrorCorrection, CommandError> {
    parse_ec_level_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unsupported QR error correction `{raw}`")))
}

fn parse_barcode_bg_patch(
    map: &serde_json::Map<String, Value>,
    default_bg: Option<String>,
) -> Result<Option<String>, CommandError> {
    match map.get("bgHex") {
        None => Ok(default_bg),
        Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => {
            if s.trim().is_empty() {
                Ok(None)
            } else {
                Ok(Some(normalize_hex_rgb(s)?))
            }
        }
        Some(_) => Err(CommandError::BadRequest(
            "parameter `bgHex` must be a hex string or null".to_owned(),
        )),
    }
}

fn barcode_spec_to_json(drawing_id: NodeId, spec: &BarcodeSpec) -> Value {
    json!({
        "drawingId": drawing_id.0,
        "symbology": symbology_id_str(spec.symbology),
        "payload": spec.payload,
        "ecLevel": ec_level_id_str(spec.ec_level),
        "fgHex": spec.fg_hex,
        "bgHex": spec.bg_hex,
        "showHumanText": spec.show_human_text,
        "widthEmu": spec.width_emu,
        "heightEmu": spec.height_emu,
    })
}

fn read_barcode_summary_json(
    session: &EditorSession,
    drawing_id: NodeId,
) -> Result<Value, CommandError> {
    let story = session.selection().story();
    let (_, part) = story_part_and_id(session.package(), story).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let elem = find_element_in_part(part, drawing_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    let spec = read_barcode_spec(elem).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "selected drawing is not a barcode".to_owned(),
        ))
    })?;
    Ok(barcode_spec_to_json(drawing_id, &spec))
}

fn build_barcode_spec_from_map(
    map: &serde_json::Map<String, Value>,
    base: BarcodeSpec,
) -> Result<BarcodeSpec, CommandError> {
    let symbology = match opt_str(map, "symbology")? {
        Some(raw) => parse_barcode_symbology_arg(raw)?,
        None => base.symbology,
    };
    let payload = match opt_str(map, "payload")? {
        Some(s) => s.to_owned(),
        None => base.payload,
    };
    let ec_level = match opt_str(map, "ecLevel")? {
        Some(raw) => parse_barcode_ec_arg(raw)?,
        None => base.ec_level,
    };
    let fg_hex = match opt_str(map, "fgHex")? {
        Some(raw) => normalize_hex_rgb(raw)?,
        None => base.fg_hex,
    };
    let bg_hex = parse_barcode_bg_patch(map, base.bg_hex)?;
    let show_human_text = opt_bool(map, "showHumanText")?.unwrap_or(base.show_human_text);
    let width_emu = opt_i64(map, "widthEmu")?.unwrap_or(base.width_emu);
    let height_emu = opt_i64(map, "heightEmu")?.unwrap_or(base.height_emu);
    Ok(BarcodeSpec {
        symbology,
        payload,
        ec_level,
        fg_hex,
        bg_hex,
        show_human_text,
        width_emu,
        height_emu,
    })
}

fn exec_insert_barcode(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "symbology",
            "payload",
            "ecLevel",
            "fgHex",
            "bgHex",
            "showHumanText",
            "widthEmu",
            "heightEmu",
            "paragraphId",
            "offset",
            "anchor",
            "headEnd",
            "tailEnd",
        ],
    )?;
    let spec = build_barcode_spec_from_map(map, BarcodeSpec::default())?;
    let anchor = parse_optional_drawing_anchor(map.get("anchor"))?;
    let is_inline = anchor.is_none();
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));

    let change = session.transact_story(
        story.clone(),
        [TreeDocOp::InsertBarcode {
            paragraph_id,
            offset,
            spec,
            anchor,
        }],
        TransactionOptions::interactive(),
    )?;
    let drawing_id =
        story_part(session.package(), &story).and_then(|part| {
            change.created_nodes.iter().copied().find(|&id| {
                find_element_in_part(part, id).is_some_and(|e| e.kind == NodeKind::Drawing)
            })
        });
    if let Some(id) = drawing_id {
        if is_inline {
            let part_id = story_part_and_id(session.package(), &story)
                .map(|(pid, _)| pid)
                .unwrap_or_else(|| session.selection().part_id().clone());
            let next_offset = u32::try_from(offset.saturating_add(1)).unwrap_or(u32::MAX);
            let mut next_sel = crate::selection::DocumentSelection::collapsed(
                story.clone(),
                rocx_layout::CaretPosition {
                    part_id,
                    paragraph_id,
                    utf16_offset: next_offset,
                },
            );
            next_sel.set_selected_drawing(Some(id));
            let _ = session.set_selection(next_sel);
        } else {
            session
                .selection_mut_direct()
                .set_selected_drawing(Some(id));
        }
        return Ok((true, read_barcode_summary_json(session, id)?));
    }
    Ok((true, json!({ "drawingId": Value::Null })))
}

fn exec_barcode_update(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "drawingId",
            "symbology",
            "payload",
            "ecLevel",
            "fgHex",
            "bgHex",
            "showHumanText",
            "widthEmu",
            "heightEmu",
        ],
    )?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    let story = session.selection().story().clone();
    let (_, part) = story_part_and_id(session.package(), &story).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "active story part not found".to_owned(),
        ))
    })?;
    let current = find_element_in_part(part, drawing_id)
        .and_then(read_barcode_spec)
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(
                "selected drawing is not a barcode".to_owned(),
            ))
        })?;
    let spec = build_barcode_spec_from_map(map, current)?;
    session.transact_story(
        story,
        [TreeDocOp::UpdateBarcode { drawing_id, spec }],
        TransactionOptions::interactive(),
    )?;
    Ok((true, read_barcode_summary_json(session, drawing_id)?))
}

fn exec_barcode_inspect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["drawingId"])?;
    let drawing_id = resolve_target_drawing_id(session, map)?;
    Ok((false, read_barcode_summary_json(session, drawing_id)?))
}

fn embedded_kind_id_str(kind: EmbeddedObjectKind) -> &'static str {
    match kind {
        EmbeddedObjectKind::OleObject => "oleObject",
        EmbeddedObjectKind::Audio => "audio",
        EmbeddedObjectKind::Video => "video",
        EmbeddedObjectKind::OnlineMedia => "onlineMedia",
    }
}

fn embedded_summary_to_json(s: &EmbeddedObjectSummary) -> Value {
    json!({
        "nodeId": s.node_id.0,
        "drawingId": s.node_id.0,
        "partId": s.part_id.as_str(),
        "kind": embedded_kind_id_str(s.kind),
        "label": s.label,
        "filename": s.filename,
        "kindBadge": s.kind_badge,
        "sizeLabel": s.size_label,
        "sizeBytes": s.size_bytes,
        "progId": s.prog_id,
        "onlineUrl": s.online_url,
        "targetPart": s.target_part.as_ref().map(PartId::as_str),
        "displayAsIcon": s.display_as_icon,
    })
}

fn summarize_embedded_in_part(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    part: &OoxmlPart,
    elem: &OoxmlElement,
    node_id: NodeId,
) -> Result<EmbeddedObjectSummary, CommandError> {
    let para_id = find_enclosing_paragraph(&part.root, node_id, None);
    read_embedded_object_summary(pkg, part_id, elem, para_id).ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "node is not an embedded OLE object or media card".to_owned(),
        ))
    })
}

fn read_embedded_summary_in_explicit_part(
    session: &EditorSession,
    part_id: &PartId,
    node_id: NodeId,
) -> Result<(Option<StoryScope>, EmbeddedObjectSummary), CommandError> {
    let pkg = session.package();
    let part = pkg
        .part(part_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    let elem = find_element_in_part(part, node_id)
        .ok_or(CommandError::Rejected(StoreRejection::NodeNotFound))?;
    let summary = summarize_embedded_in_part(pkg, part_id, part, elem, node_id)?;
    let story = story_scope_for_part_id(pkg, part_id);
    Ok((story, summary))
}

fn read_embedded_summary_with_story(
    session: &EditorSession,
    node_id: NodeId,
    explicit_part: Option<&PartId>,
) -> Result<(Option<StoryScope>, EmbeddedObjectSummary), CommandError> {
    if let Some(part_id) = explicit_part {
        return read_embedded_summary_in_explicit_part(session, part_id, node_id);
    }
    let pkg = session.package();
    if let Some((story, part_id, part, elem)) =
        resolve_story_and_part_matching(session, node_id, |p, pid, el| {
            read_embedded_object_summary(p, pid, el, None).is_some()
        })
    {
        let summary = summarize_embedded_in_part(pkg, &part_id, part, elem, node_id)?;
        return Ok((Some(story), summary));
    }
    let mut saw_non_embedded = false;
    for (part_id, part) in pkg.parts() {
        if part_id.as_str().ends_with(".rels") {
            continue;
        }
        if let Some(elem) = find_element_in_part(part, node_id) {
            if let Ok(summary) = summarize_embedded_in_part(pkg, part_id, part, elem, node_id) {
                return Ok((None, summary));
            }
            saw_non_embedded = true;
        }
    }
    if saw_non_embedded {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "node is not an embedded OLE object or media card".to_owned(),
        )));
    }
    Err(CommandError::Rejected(StoreRejection::NodeNotFound))
}

fn read_embedded_summary_struct(
    session: &EditorSession,
    node_id: NodeId,
) -> Result<EmbeddedObjectSummary, CommandError> {
    read_embedded_summary_with_story(session, node_id, None).map(|(_, summary)| summary)
}

fn parse_opt_part_id(map: &serde_json::Map<String, Value>) -> Result<Option<PartId>, CommandError> {
    opt_str(map, "partId")?
        .map(PartId::new)
        .transpose()
        .map_err(|e| CommandError::BadRequest(e.to_string()))
}

fn read_embedded_summary_json(
    session: &EditorSession,
    node_id: NodeId,
) -> Result<Value, CommandError> {
    let summary = read_embedded_summary_struct(session, node_id)?;
    Ok(embedded_summary_to_json(&summary))
}

fn read_sandboxed_media_payload(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
    max_bytes: usize,
) -> Result<Option<(String, Vec<u8>)>, CommandError> {
    let path_opt = opt_str(map, "path")?;
    let b64_opt = opt_str(map, "bytesBase64")?;
    if path_opt.is_some() && b64_opt.is_some() {
        return Err(CommandError::BadRequest(
            "specify either `path` or `bytesBase64`, not both".to_owned(),
        ));
    }
    if let Some(raw_path) = path_opt {
        let path = resolve_read_str(session, raw_path)?;
        let bytes = read_bounded_file(&path, max_bytes)?;
        let leaf = match opt_str(map, "filename")? {
            Some(name) => name.to_owned(),
            None => path
                .file_name()
                .and_then(|s| s.to_str())
                .map(str::to_owned)
                .ok_or_else(|| {
                    CommandError::BadRequest("invalid file path leaf name".to_owned())
                })?,
        };
        return Ok(Some((leaf, bytes)));
    }
    if let Some(b64) = b64_opt {
        let filename = req_str(map, "filename")?.to_owned();
        let bytes = decode_base64_bounded(b64, max_bytes)?;
        return Ok(Some((filename, bytes)));
    }
    Ok(None)
}

fn mime_for_image_ext(path: &std::path::Path) -> Result<&'static str, CommandError> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => Ok("image/png"),
        Some("jpg") | Some("jpeg") => Ok("image/jpeg"),
        Some("gif") => Ok("image/gif"),
        Some("bmp") => Ok("image/bmp"),
        Some("tif") | Some("tiff") => Ok("image/tiff"),
        Some("webp") => Ok("image/webp"),
        Some("jxl") => Ok("image/jxl"),
        Some("svg") => Ok("image/svg+xml"),
        _ => Err(CommandError::BadRequest(
            "poster image must have an allowlisted image extension".to_owned(),
        )),
    }
}

fn read_optional_poster_image(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<Option<MediaPosterImage>, CommandError> {
    let path_opt = opt_str(map, "posterPath")?;
    let b64_opt = opt_str(map, "posterBytesBase64")?;
    if path_opt.is_some() && b64_opt.is_some() {
        return Err(CommandError::BadRequest(
            "specify either `posterPath` or `posterBytesBase64`, not both".to_owned(),
        ));
    }
    let max_bytes = session.resource_limits().max_part_bytes;
    if let Some(raw_poster) = path_opt {
        let path = resolve_read_str(session, raw_poster)?;
        let mime = mime_for_image_ext(&path)?.to_owned();
        let bytes = read_bounded_file(&path, max_bytes)?;
        return Ok(Some(MediaPosterImage {
            content_type: mime,
            bytes,
        }));
    }
    if let Some(b64) = b64_opt {
        let bytes = decode_base64_bounded(b64, max_bytes)?;
        let content_type = opt_str(map, "posterContentType")?
            .unwrap_or("image/png")
            .to_owned();
        return Ok(Some(MediaPosterImage {
            content_type,
            bytes,
        }));
    }
    Ok(None)
}

fn resolve_target_embedded_node_id(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<NodeId, CommandError> {
    opt_node_id(map, "nodeId")?
        .or(opt_node_id(map, "drawingId")?)
        .or_else(|| session.selection().selected_drawing())
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(localized_reason(
                session,
                "disabledReason.noDrawing",
            )))
        })
}

fn ensure_paragraph_unprotected(
    session: &EditorSession,
    story: &StoryScope,
    paragraph_id: NodeId,
) -> Result<(), CommandError> {
    if let Some((part_id, part)) = story_part_and_id(session.package(), story) {
        check_paragraphs_unprotected(session, story, &part_id, &part.root, &[paragraph_id])?;
    }
    Ok(())
}

fn exec_insert_ole_object(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "path",
            "filename",
            "bytesBase64",
            "progId",
            "displayAsIcon",
            "paragraphId",
            "offset",
        ],
    )?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    ensure_paragraph_unprotected(session, &story, paragraph_id)?;

    let max_bytes = MAX_EMBEDDED_OBJECT_BYTES.min(session.resource_limits().max_part_bytes);
    let (filename, bytes) =
        read_sandboxed_media_payload(session, map, max_bytes)?.ok_or_else(|| {
            CommandError::BadRequest("insert.oleObject requires `path` or `bytesBase64`".to_owned())
        })?;
    let prog_id = opt_str(map, "progId")?.map(str::to_owned);
    let display_as_icon = opt_bool(map, "displayAsIcon")?.unwrap_or(true);

    let change = session.transact_story(
        story,
        [TreeDocOp::InsertOleObject {
            paragraph_id,
            offset,
            filename,
            bytes,
            prog_id,
            display_as_icon,
        }],
        TransactionOptions::interactive(),
    )?;
    let node_id = change.created_nodes.first().copied();
    if let Some(id) = node_id {
        session
            .selection_mut_direct()
            .set_selected_drawing(Some(id));
        return Ok((true, read_embedded_summary_json(session, id)?));
    }
    Ok((true, json!({ "nodeId": Value::Null })))
}

fn exec_insert_media(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "path",
            "filename",
            "bytesBase64",
            "url",
            "title",
            "label",
            "posterPath",
            "posterBytesBase64",
            "posterContentType",
            "widthEmu",
            "heightEmu",
            "paragraphId",
            "offset",
            "anchor",
            "headEnd",
            "tailEnd",
        ],
    )?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset = opt_usize(map, "offset")?.unwrap_or(u32_to_usize(ordered.start.utf16_offset));
    ensure_paragraph_unprotected(session, &story, paragraph_id)?;

    let anchor = parse_optional_drawing_anchor(map.get("anchor"))?;
    let width_emu = opt_i64(map, "widthEmu")?;
    let height_emu = opt_i64(map, "heightEmu")?;
    let label = opt_str(map, "label")?
        .or(opt_str(map, "title")?)
        .map(str::to_owned);
    let max_bytes = MAX_EMBEDDED_OBJECT_BYTES.min(session.resource_limits().max_part_bytes);
    let file_payload = read_sandboxed_media_payload(session, map, max_bytes)?;
    let url_opt = opt_str(map, "url")?;

    let spec = match (file_payload, url_opt) {
        (Some(_), Some(_)) => {
            return Err(CommandError::BadRequest(
                "insert.media cannot specify both a local file and `url`".to_owned(),
            ));
        }
        (Some((filename, bytes)), None) => {
            let poster_image = read_optional_poster_image(session, map)?;
            EmbeddedMediaSpec::LocalMedia {
                filename,
                bytes,
                label,
                width_emu,
                height_emu,
                poster_image,
                anchor,
            }
        }
        (None, Some(url)) => EmbeddedMediaSpec::OnlineMedia {
            url: url.to_owned(),
            title: label,
            width_emu,
            height_emu,
            anchor,
        },
        (None, None) => {
            return Err(CommandError::BadRequest(
                "insert.media requires `path`, `bytesBase64`, or `url`".to_owned(),
            ));
        }
    };

    let change = session.transact_story(
        story,
        [TreeDocOp::InsertEmbeddedMedia {
            paragraph_id,
            offset,
            spec,
        }],
        TransactionOptions::interactive(),
    )?;
    let node_id = change.created_nodes.first().copied();
    if let Some(id) = node_id {
        session
            .selection_mut_direct()
            .set_selected_drawing(Some(id));
        return Ok((true, read_embedded_summary_json(session, id)?));
    }
    Ok((true, json!({ "nodeId": Value::Null })))
}

fn exec_media_extract(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["nodeId", "drawingId", "partId", "outputPath", "path"],
    )?;
    let node_id = resolve_target_embedded_node_id(session, map)?;
    let explicit_part = parse_opt_part_id(map)?;
    let raw_out = opt_str(map, "outputPath")?
        .or(opt_str(map, "path")?)
        .ok_or_else(|| {
            CommandError::BadRequest("media.extract requires `outputPath`".to_owned())
        })?;
    let (_, summary) = read_embedded_summary_with_story(session, node_id, explicit_part.as_ref())?;
    let (out_name, bytes) =
        extract_embedded_object_bytes_in_part(session.package(), &summary.part_id, node_id)?;
    let written = write_document_bytes(
        session.sandbox(),
        std::path::Path::new(raw_out.trim()),
        &bytes,
    )?;
    Ok((
        false,
        json!({
            "nodeId": node_id.0,
            "filename": out_name,
            "bytesWritten": bytes.len(),
            "outputPath": written.to_string_lossy(),
        }),
    ))
}

fn exec_media_remove(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["nodeId", "drawingId", "partId"])?;
    let node_id = resolve_target_embedded_node_id(session, map)?;
    let explicit_part = parse_opt_part_id(map)?;
    let (story_opt, summary) =
        read_embedded_summary_with_story(session, node_id, explicit_part.as_ref())?;
    let story = story_opt.ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "embedded object is not inside an editable story part".to_owned(),
        ))
    })?;
    if let Some(paragraph_id) = summary.paragraph_id {
        ensure_paragraph_unprotected(session, &story, paragraph_id)?;
    }
    session.transact_story(
        story,
        [TreeDocOp::DeleteEmbeddedObject { node_id }],
        TransactionOptions::interactive(),
    )?;
    if session.selection().selected_drawing() == Some(node_id) {
        session.selection_mut_direct().set_selected_drawing(None);
    }
    Ok((true, json!({ "nodeId": node_id.0 })))
}

fn reject_media_update_keys(
    map: &serde_json::Map<String, Value>,
    forbidden: &[&str],
    context: &str,
) -> Result<(), CommandError> {
    for &key in forbidden {
        if map.contains_key(key) {
            return Err(CommandError::BadRequest(format!(
                "media.update for {context} does not accept `{key}`"
            )));
        }
    }
    Ok(())
}

fn build_embedded_update_spec(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
    summary: &EmbeddedObjectSummary,
) -> Result<EmbeddedObjectUpdateSpec, CommandError> {
    match summary.kind {
        EmbeddedObjectKind::OleObject => {
            reject_media_update_keys(
                map,
                &[
                    "url",
                    "title",
                    "label",
                    "posterPath",
                    "posterBytesBase64",
                    "posterContentType",
                ],
                "OLE object",
            )?;
            let display_as_icon = opt_bool(map, "displayAsIcon")?.ok_or_else(|| {
                CommandError::BadRequest(
                    "media.update for OLE object requires `displayAsIcon`".to_owned(),
                )
            })?;
            Ok(EmbeddedObjectUpdateSpec::Ole { display_as_icon })
        }
        EmbeddedObjectKind::Audio | EmbeddedObjectKind::Video => {
            reject_media_update_keys(map, &["url", "displayAsIcon"], "local media")?;
            let label = opt_str(map, "label")?
                .or(opt_str(map, "title")?)
                .map(str::to_owned);
            let poster_image = read_optional_poster_image(session, map)?;
            if label.is_none() && poster_image.is_none() {
                return Err(CommandError::BadRequest(
                    "media.update for local media requires `label` or poster image".to_owned(),
                ));
            }
            Ok(EmbeddedObjectUpdateSpec::Media {
                label,
                poster_image,
            })
        }
        EmbeddedObjectKind::OnlineMedia => {
            reject_media_update_keys(
                map,
                &[
                    "displayAsIcon",
                    "posterPath",
                    "posterBytesBase64",
                    "posterContentType",
                ],
                "online media",
            )?;
            let url_arg = opt_str(map, "url")?.map(str::to_owned);
            let title_arg = opt_str(map, "title")?
                .or(opt_str(map, "label")?)
                .map(str::to_owned);
            if url_arg.is_none() && title_arg.is_none() {
                return Err(CommandError::BadRequest(
                    "media.update for online media requires `url` or `title`".to_owned(),
                ));
            }
            let url = url_arg
                .or_else(|| summary.online_url.clone())
                .ok_or_else(|| {
                    CommandError::Rejected(StoreRejection::InvalidOperation(
                        "existing online media card is missing `url`".to_owned(),
                    ))
                })?;
            let title = title_arg.or_else(|| Some(summary.label.clone()));
            Ok(EmbeddedObjectUpdateSpec::OnlineMedia { url, title })
        }
    }
}

fn exec_media_update(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "nodeId",
            "drawingId",
            "partId",
            "displayAsIcon",
            "url",
            "title",
            "label",
            "posterPath",
            "posterBytesBase64",
            "posterContentType",
        ],
    )?;
    let node_id = resolve_target_embedded_node_id(session, map)?;
    let explicit_part = parse_opt_part_id(map)?;
    let (story_opt, summary) =
        read_embedded_summary_with_story(session, node_id, explicit_part.as_ref())?;
    let part_id = summary.part_id.clone();
    let story = story_opt.ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "embedded object is not inside an editable story part".to_owned(),
        ))
    })?;
    if let Some(paragraph_id) = summary.paragraph_id {
        ensure_paragraph_unprotected(session, &story, paragraph_id)?;
    }
    let spec = build_embedded_update_spec(session, map, &summary)?;
    session.transact_story(
        story,
        [TreeDocOp::UpdateEmbeddedObject { node_id, spec }],
        TransactionOptions::interactive(),
    )?;
    let (_, updated_summary) = read_embedded_summary_with_story(session, node_id, Some(&part_id))?;
    Ok((true, embedded_summary_to_json(&updated_summary)))
}

fn exec_media_inspect(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["nodeId", "drawingId", "partId"])?;
    let explicit_part = parse_opt_part_id(map)?;
    if let Some(target_id) = opt_node_id(map, "nodeId")?.or(opt_node_id(map, "drawingId")?) {
        let (_, summary) =
            read_embedded_summary_with_story(session, target_id, explicit_part.as_ref())?;
        return Ok((false, embedded_summary_to_json(&summary)));
    }
    if let Some(selected_id) = session.selection().selected_drawing()
        && let Ok(summary) = read_embedded_summary_json(session, selected_id)
    {
        return Ok((false, summary));
    }
    let items: Vec<Value> = list_embedded_objects(session.package())
        .iter()
        .map(embedded_summary_to_json)
        .collect();
    Ok((false, json!({ "items": items })))
}

struct TableLocation {
    table_id: NodeId,
    row_id: NodeId,
    cell_id: NodeId,
    row_index: usize,
    col_index: usize,
}

pub(crate) fn selection_in_table(session: &EditorSession) -> bool {
    if !session.selection().table_cells().is_empty() {
        return true;
    }
    let ordered = session.ordered_selection();
    let Some(part) = story_part(session.package(), session.selection().story()) else {
        return false;
    };
    find_table_location_in_elem(&part.root, ordered.start.paragraph_id).is_some()
        || (ordered.end.paragraph_id != ordered.start.paragraph_id
            && find_table_location_in_elem(&part.root, ordered.end.paragraph_id).is_some())
}

fn resolve_table_location(session: &EditorSession) -> Option<TableLocation> {
    let story = session.selection().story();
    let ordered = session.ordered_selection();
    let part = story_part(session.package(), story)?;
    find_table_location_in_elem(&part.root, ordered.start.paragraph_id)
}

fn find_table_location_in_elem(elem: &OoxmlElement, target_para: NodeId) -> Option<TableLocation> {
    if elem.is_wml("tbl") {
        let mut row_idx = 0usize;
        for child in &elem.children {
            let Some(tr) = child.as_element().filter(|e| e.is_wml("tr")) else {
                continue;
            };
            let mut col_idx = 0usize;
            for tc_node in &tr.children {
                let Some(tc) = tc_node.as_element().filter(|e| e.is_wml("tc")) else {
                    continue;
                };
                if subtree_contains_node(tc, target_para) {
                    for inner in &tc.children {
                        if let Some(ie) = inner.as_element()
                            && let Some(deeper) = find_table_location_in_elem(ie, target_para)
                        {
                            return Some(deeper);
                        }
                    }
                    return Some(TableLocation {
                        table_id: elem.id,
                        row_id: tr.id,
                        cell_id: tc.id,
                        row_index: row_idx,
                        col_index: col_idx,
                    });
                }
                col_idx += 1;
            }
            row_idx += 1;
        }
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_table_location_in_elem(ce, target_para)
        {
            return Some(found);
        }
    }
    None
}

fn subtree_contains_node(elem: &OoxmlElement, target: NodeId) -> bool {
    if elem.id == target {
        return true;
    }
    elem.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|e| subtree_contains_node(e, target))
    })
}

fn collect_table_cell_ids(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    for child in &elem.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if ce.is_wml("tr") {
            for tc_node in &ce.children {
                if let Some(tc) = tc_node.as_element().filter(|e| e.is_wml("tc")) {
                    out.push(tc.id);
                }
            }
        }
    }
}

fn first_paragraph_inside(elem: &OoxmlElement) -> Option<NodeId> {
    if elem.kind == NodeKind::Paragraph {
        return Some(elem.id);
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(p) = first_paragraph_inside(ce)
        {
            return Some(p);
        }
    }
    None
}

fn first_child_element_by_name(elem: &OoxmlElement, local: &str) -> Option<NodeId> {
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            if ce.is_wml(local) {
                return Some(ce.id);
            }
            if let Some(found) = first_child_element_by_name(ce, local) {
                return Some(found);
            }
        }
    }
    None
}

fn resolve_target_cell_ids(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<Vec<NodeId>, CommandError> {
    if let Some(ids) = opt_node_id_list(map, "cellIds")? {
        return Ok(ids);
    }
    let selected = session.selection().table_cells();
    if !selected.is_empty() {
        return Ok(selected.to_vec());
    }
    if let Some(loc) = resolve_table_location(session) {
        return Ok(vec![loc.cell_id]);
    }
    Err(CommandError::BadRequest(
        "no table cells targeted".to_owned(),
    ))
}

fn resolve_target_drawing_id(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<NodeId, CommandError> {
    opt_node_id(map, "drawingId")?
        .or_else(|| session.selection().selected_drawing())
        .ok_or_else(|| {
            CommandError::Rejected(StoreRejection::InvalidOperation(localized_reason(
                session,
                "disabledReason.noDrawing",
            )))
        })
}

pub(crate) fn active_sdt_id(session: &EditorSession) -> Option<NodeId> {
    session
        .selection()
        .selected_sdt()
        .or_else(|| ancestor_sdt_id(session))
}

fn ancestor_sdt_id(session: &EditorSession) -> Option<NodeId> {
    let story = session.selection().story();
    let ordered = session.ordered_selection();
    let part = story_part(session.package(), story)?;
    find_enclosing_sdt(&part.root, ordered.start.paragraph_id, None).or_else(|| {
        find_element_in_part(part, ordered.start.paragraph_id)
            .and_then(|para| inline_sdt_at_utf16(para, u32_to_usize(ordered.start.utf16_offset)))
    })
}

fn find_enclosing_sdt(
    elem: &OoxmlElement,
    target: NodeId,
    cur_sdt: Option<NodeId>,
) -> Option<NodeId> {
    let next_sdt = if elem.is_wml("sdt") {
        Some(elem.id)
    } else {
        cur_sdt
    };
    if elem.id == target {
        return next_sdt;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element()
            && let Some(found) = find_enclosing_sdt(ce, target, next_sdt)
        {
            return Some(found);
        }
    }
    None
}

fn parse_opt_i32_list(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<i32>>, CommandError> {
    let Some(raw) = map.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest(format!("`{key}` must be integer array")))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let v = item
            .as_i64()
            .ok_or_else(|| CommandError::BadRequest(format!("`{key}` items must be integers")))?;
        let i = i32::try_from(v)
            .map_err(|_| CommandError::BadRequest(format!("`{key}` item out of i32 range")))?;
        out.push(i);
    }
    Ok(Some(out))
}

fn parse_table_borders(raw: Option<&Value>) -> Result<Vec<TableBorderWrite>, CommandError> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`borders` must be an array".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item
            .as_object()
            .ok_or_else(|| CommandError::BadRequest("border item must be object".to_owned()))?;
        let edge = match req_str(obj, "edge")? {
            "top" => TableBorderEdge::Top,
            "left" => TableBorderEdge::Left,
            "bottom" => TableBorderEdge::Bottom,
            "right" => TableBorderEdge::Right,
            "insideH" => TableBorderEdge::InsideH,
            "insideV" => TableBorderEdge::InsideV,
            "tl2br" => TableBorderEdge::Tl2Br,
            "tr2bl" => TableBorderEdge::Tr2Bl,
            other => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported table border edge `{other}`"
                )));
            }
        };
        let style = req_str(obj, "val")?;
        let mut bw = TableBorderWrite::new(edge, style);
        bw.size_eighths_pt = opt_u32(obj, "sizeEighthsPt")?;
        bw.space_pt = opt_u32(obj, "spacePt")?;
        bw.color = match opt_str(obj, "color")? {
            Some(c) => Some(validate_hex_or_auto(c)?),
            None => None,
        };
        out.push(bw);
    }
    Ok(out)
}

fn parse_toc_entries(raw: Option<&Value>) -> Result<Vec<TocEntry>, CommandError> {
    let Some(val) = raw else {
        return Ok(Vec::new());
    };
    let arr = val
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`entries` must be an array".to_owned()))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let obj = item
            .as_object()
            .ok_or_else(|| CommandError::BadRequest("TOC entry must be object".to_owned()))?;
        let level_u64 = opt_u64(obj, "level")?.unwrap_or(1);
        let level = u8::try_from(level_u64)
            .map_err(|_| CommandError::BadRequest("invalid TOC level".to_owned()))?;
        out.push(TocEntry {
            title: req_str(obj, "title")?.to_owned(),
            page_number: opt_str(obj, "pageNumber")?.unwrap_or("1").to_owned(),
            bookmark: opt_str(obj, "bookmark")?.map(ToOwned::to_owned),
            level,
        });
    }
    Ok(out)
}

fn parse_form_validation_rule_value(
    raw: &Value,
) -> Result<Option<FormValidationRule>, CommandError> {
    if raw.is_null() {
        return Ok(None);
    }
    let rule = match raw {
        Value::String(s) => match s.as_str() {
            "none" => FormValidationRule::None,
            "email" => FormValidationRule::Email,
            "phone" => FormValidationRule::Phone,
            "zipCode" | "zip" => FormValidationRule::ZipCode,
            other => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported form validation rule `{other}`"
                )));
            }
        },
        Value::Object(obj) => {
            let kind = opt_str(obj, "rule")?
                .or(opt_str(obj, "type")?)
                .unwrap_or("none");
            match kind {
                "none" => FormValidationRule::None,
                "email" => FormValidationRule::Email,
                "phone" => FormValidationRule::Phone,
                "zipCode" | "zip" => FormValidationRule::ZipCode,
                "numberRange" => FormValidationRule::NumberRange {
                    min: opt_f64(obj, "min")?,
                    max: opt_f64(obj, "max")?,
                },
                "regex" => FormValidationRule::Regex {
                    pattern: req_str(obj, "pattern")?.to_owned(),
                    message: opt_str(obj, "message")?.map(ToOwned::to_owned),
                },
                other => {
                    return Err(CommandError::BadRequest(format!(
                        "unsupported form validation rule `{other}`"
                    )));
                }
            }
        }
        _ => {
            return Err(CommandError::BadRequest(
                "`validation` must be null, string, or object".to_owned(),
            ));
        }
    };
    rule.validate()
        .map_err(|e| CommandError::BadRequest(e.to_string()))?;
    Ok(Some(rule))
}

fn parse_content_control_kind(
    map: &serde_json::Map<String, Value>,
    signature_provider: &dyn rocx_contracts::OoxmlSignatureProvider,
) -> Result<ContentControlKind, CommandError> {
    let raw_kind = opt_str(map, "kind")?.unwrap_or("plainText");
    rocx_store::authorize_signature_control_kind(raw_kind, Some(signature_provider))
        .map_err(CommandError::Rejected)?;
    match raw_kind {
        "plainText" => Ok(ContentControlKind::PlainText),
        "richText" => Ok(ContentControlKind::RichText),
        "picture" => Ok(ContentControlKind::Picture),
        "checkbox" => Ok(ContentControlKind::Checkbox {
            checked: opt_bool(map, "checked")?.unwrap_or(false),
        }),
        "dropdown" | "dropDownList" | "comboBox" => {
            let combo_box = opt_bool(map, "comboBox")?.unwrap_or(raw_kind == "comboBox");
            let items_arr = map
                .get("items")
                .and_then(|v| v.as_array())
                .map_or(&[][..], Vec::as_slice);
            let mut items = Vec::with_capacity(items_arr.len());
            for item in items_arr {
                let obj = item.as_object().ok_or_else(|| {
                    CommandError::BadRequest("dropdown item must be object".to_owned())
                })?;
                items.push(ContentControlListItem {
                    display_text: req_str(obj, "displayText")?.to_owned(),
                    value: opt_str(obj, "value")?
                        .unwrap_or(req_str(obj, "displayText")?)
                        .to_owned(),
                });
            }
            Ok(ContentControlKind::Dropdown { items, combo_box })
        }
        "date" => Ok(ContentControlKind::Date {
            format: opt_str(map, "format")?.map(ToOwned::to_owned),
            locale: opt_str(map, "locale")?.map(ToOwned::to_owned),
        }),
        "signature" | "signatureLine" | "signature_line" | "digitalSignature"
        | "digital_signature" | "sig" => Ok(ContentControlKind::SignatureLine),
        "group" => Ok(ContentControlKind::Group),
        "equation" => Ok(ContentControlKind::Equation),
        "citation" => Ok(ContentControlKind::Citation),
        "bibliography" => Ok(ContentControlKind::Bibliography),
        "docPartObj" | "buildingBlock" => Ok(ContentControlKind::DocPartObj {
            gallery: opt_str(map, "gallery")?.map(ToOwned::to_owned),
            category: opt_str(map, "category")?.map(ToOwned::to_owned),
            unique: opt_bool(map, "unique")?.unwrap_or(false),
        }),
        "docPartList" | "buildingBlockGallery" => Ok(ContentControlKind::DocPartList {
            gallery: opt_str(map, "gallery")?.map(ToOwned::to_owned),
            category: opt_str(map, "category")?.map(ToOwned::to_owned),
            unique: opt_bool(map, "unique")?.unwrap_or(false),
        }),
        "repeatingSection" => {
            let allow_insert_delete = match opt_bool(map, "allowInsertDelete")? {
                Some(v) => v,
                None => !opt_bool(map, "doNotAllowInsertDelete")?.unwrap_or(false),
            };
            Ok(ContentControlKind::RepeatingSection {
                section_title: opt_str(map, "sectionTitle")?.map(ToOwned::to_owned),
                allow_insert_delete,
            })
        }
        "repeatingSectionItem" => Ok(ContentControlKind::RepeatingSectionItem),
        other => Err(CommandError::BadRequest(format!(
            "unsupported content control kind `{other}`"
        ))),
    }
}

fn parse_opt_sdt_lock(raw: Option<&str>) -> Result<Option<ContentControlLock>, CommandError> {
    match raw {
        None => Ok(None),
        Some("unlocked") => Ok(Some(ContentControlLock::Unlocked)),
        Some("sdtLocked") => Ok(Some(ContentControlLock::SdtLocked)),
        Some("contentLocked") => Ok(Some(ContentControlLock::ContentLocked)),
        Some("sdtContentLocked") => Ok(Some(ContentControlLock::SdtContentLocked)),
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported content control lock `{other}`"
        ))),
    }
}

fn parse_drawing_wrap_with_default_behind(
    map: &serde_json::Map<String, Value>,
) -> Result<(DrawingWrap, bool), CommandError> {
    let wrap_text = match opt_str(map, "wrapText")?.unwrap_or("bothSides") {
        "bothSides" => DrawingWrapText::BothSides,
        "left" => DrawingWrapText::Left,
        "right" => DrawingWrapText::Right,
        "largest" => DrawingWrapText::Largest,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported wrapText `{other}`"
            )));
        }
    };
    match req_str(map, "mode")? {
        "inline" => Ok((DrawingWrap::Inline, false)),
        "none" | "inFrontOfText" => Ok((DrawingWrap::None, false)),
        "behindText" => Ok((DrawingWrap::None, true)),
        "square" => Ok((DrawingWrap::Square { wrap_text }, false)),
        "tight" => Ok((
            DrawingWrap::Tight {
                wrap_text,
                polygon: None,
            },
            false,
        )),
        "through" => Ok((
            DrawingWrap::Through {
                wrap_text,
                polygon: None,
            },
            false,
        )),
        "topAndBottom" => Ok((DrawingWrap::TopAndBottom, false)),
        other => Err(CommandError::BadRequest(format!(
            "unsupported wrap mode `{other}`"
        ))),
    }
}

fn parse_horizontal_relative_from(
    raw: Option<&str>,
) -> Result<HorizontalRelativeFrom, CommandError> {
    match raw.unwrap_or("column") {
        "margin" => Ok(HorizontalRelativeFrom::Margin),
        "page" => Ok(HorizontalRelativeFrom::Page),
        "column" => Ok(HorizontalRelativeFrom::Column),
        "character" => Ok(HorizontalRelativeFrom::Character),
        "leftMargin" => Ok(HorizontalRelativeFrom::LeftMargin),
        "rightMargin" => Ok(HorizontalRelativeFrom::RightMargin),
        "insideMargin" => Ok(HorizontalRelativeFrom::InsideMargin),
        "outsideMargin" => Ok(HorizontalRelativeFrom::OutsideMargin),
        other => Err(CommandError::BadRequest(format!(
            "unsupported relativeFromH `{other}`"
        ))),
    }
}

fn parse_vertical_relative_from(raw: Option<&str>) -> Result<VerticalRelativeFrom, CommandError> {
    match raw.unwrap_or("paragraph") {
        "margin" => Ok(VerticalRelativeFrom::Margin),
        "page" => Ok(VerticalRelativeFrom::Page),
        "paragraph" => Ok(VerticalRelativeFrom::Paragraph),
        "line" => Ok(VerticalRelativeFrom::Line),
        "topMargin" => Ok(VerticalRelativeFrom::TopMargin),
        "bottomMargin" => Ok(VerticalRelativeFrom::BottomMargin),
        "insideMargin" => Ok(VerticalRelativeFrom::InsideMargin),
        "outsideMargin" => Ok(VerticalRelativeFrom::OutsideMargin),
        other => Err(CommandError::BadRequest(format!(
            "unsupported relativeFromV `{other}`"
        ))),
    }
}

fn parse_drawing_position(
    obj: &serde_json::Map<String, Value>,
) -> Result<DrawingPositionSpec, CommandError> {
    let offset_x = opt_i64(obj, "offsetXEmu")?.unwrap_or(0);
    let offset_y = opt_i64(obj, "offsetYEmu")?.unwrap_or(0);
    Ok(DrawingPositionSpec {
        relative_from_h: parse_horizontal_relative_from(opt_str(obj, "relativeFromH")?)?,
        horizontal: match opt_str(obj, "alignH")? {
            Some("left") => HorizontalPlacement::Align(HorizontalAlign::Left),
            Some("center") => HorizontalPlacement::Align(HorizontalAlign::Center),
            Some("right") => HorizontalPlacement::Align(HorizontalAlign::Right),
            Some("inside") => HorizontalPlacement::Align(HorizontalAlign::Inside),
            Some("outside") => HorizontalPlacement::Align(HorizontalAlign::Outside),
            Some(other) => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported alignH `{other}`"
                )));
            }
            None => HorizontalPlacement::OffsetEmu(offset_x),
        },
        relative_from_v: parse_vertical_relative_from(opt_str(obj, "relativeFromV")?)?,
        vertical: match opt_str(obj, "alignV")? {
            Some("top") => VerticalPlacement::Align(VerticalAlign::Top),
            Some("center") => VerticalPlacement::Align(VerticalAlign::Center),
            Some("bottom") => VerticalPlacement::Align(VerticalAlign::Bottom),
            Some("inside") => VerticalPlacement::Align(VerticalAlign::Inside),
            Some("outside") => VerticalPlacement::Align(VerticalAlign::Outside),
            Some(other) => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported alignV `{other}`"
                )));
            }
            None => VerticalPlacement::OffsetEmu(offset_y),
        },
    })
}

fn parse_optional_drawing_position(
    raw: Option<&Value>,
) -> Result<Option<DrawingPositionSpec>, CommandError> {
    let Some(val) = raw else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let obj = val
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("`position` must be an object".to_owned()))?;
    parse_drawing_position(obj).map(Some)
}

fn parse_optional_drawing_anchor(
    raw: Option<&Value>,
) -> Result<Option<DrawingAnchorSpec>, CommandError> {
    let Some(val) = raw else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let obj = val
        .as_object()
        .ok_or_else(|| CommandError::BadRequest("`anchor` must be an object".to_owned()))?;
    let (wrap, default_behind) = parse_drawing_wrap_with_default_behind(obj)?;
    let position = parse_drawing_position(obj)?;
    Ok(Some(DrawingAnchorSpec {
        position,
        wrap,
        behind_doc: opt_bool(obj, "behindDoc")?.unwrap_or(default_behind),
        allow_overlap: opt_bool(obj, "allowOverlap")?.unwrap_or(true),
    }))
}

/// R7 sandbox-gated bounded image reads.
fn read_image_payload(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<(Vec<u8>, Option<String>), CommandError> {
    let max_bytes = session.resource_limits().max_part_bytes;
    if let Some(raw_path) = opt_str(map, "path")? {
        let path = resolve_read_str(session, raw_path)?;
        let bytes = read_bounded_file(&path, max_bytes)?;
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase);
        let mime = match ext.as_deref() {
            Some("png") => Some("image/png".to_owned()),
            Some("jpg") | Some("jpeg") => Some("image/jpeg".to_owned()),
            Some("gif") => Some("image/gif".to_owned()),
            Some("bmp") => Some("image/bmp".to_owned()),
            Some("tif") | Some("tiff") => Some("image/tiff".to_owned()),
            Some("webp") => Some("image/webp".to_owned()),
            Some("jxl") => Some("image/jxl".to_owned()),
            Some("svg") => Some("image/svg+xml".to_owned()),
            _ => None,
        };
        return Ok((bytes, mime));
    }
    if let Some(b64) = opt_str(map, "bytesBase64")? {
        let bytes = decode_base64_bounded(b64, max_bytes)?;
        return Ok((bytes, None));
    }
    if let Some(arr) = map.get("bytes").and_then(|v| v.as_array()) {
        if arr.len() > max_bytes {
            return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                format!("image exceeds max_part_bytes ({max_bytes})"),
            )));
        }
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let b = item
                .as_u64()
                .and_then(|n| u8::try_from(n).ok())
                .ok_or_else(|| CommandError::BadRequest("`bytes` must be byte array".to_owned()))?;
            out.push(b);
        }
        return Ok((out, None));
    }
    Err(CommandError::BadRequest(
        "image payload requires `path`, `bytesBase64`, or `bytes`".to_owned(),
    ))
}

fn decode_base64_bounded(input: &str, max_bytes: usize) -> Result<Vec<u8>, CommandError> {
    let max_encoded = max_bytes.div_ceil(3).saturating_mul(4);
    let mut non_ws = 0usize;
    for b in input.bytes() {
        if !b.is_ascii_whitespace() {
            non_ws += 1;
            if non_ws > max_encoded {
                return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                    format!("image exceeds max_part_bytes ({max_bytes})"),
                )));
            }
        }
    }
    let mut vals = Vec::with_capacity(non_ws);
    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if b == b'=' {
            vals.push(0xFFu8);
            continue;
        }
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => {
                return Err(CommandError::BadRequest(
                    "invalid base64 character".to_owned(),
                ));
            }
        };
        vals.push(val);
    }
    if !vals.len().is_multiple_of(4) {
        return Err(CommandError::BadRequest("invalid base64 length".to_owned()));
    }
    let est = (vals.len() / 4) * 3;
    if est > max_bytes + 3 {
        return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
            format!("image exceeds max_part_bytes ({max_bytes})"),
        )));
    }
    let mut out = Vec::with_capacity(est);
    for chunk in vals.as_chunks::<4>().0 {
        if chunk[0] == 0xFF || chunk[1] == 0xFF {
            return Err(CommandError::BadRequest(
                "invalid base64 padding".to_owned(),
            ));
        }
        out.push((chunk[0] << 2) | (chunk[1] >> 4));
        if chunk[2] != 0xFF {
            out.push((chunk[1] << 4) | (chunk[2] >> 2));
            if chunk[3] != 0xFF {
                out.push((chunk[2] << 6) | chunk[3]);
            }
        } else if chunk[3] != 0xFF {
            return Err(CommandError::BadRequest(
                "invalid base64 padding".to_owned(),
            ));
        }
        if out.len() > max_bytes {
            return Err(CommandError::Engine(EngineError::ResourceLimitExceeded(
                format!("image exceeds max_part_bytes ({max_bytes})"),
            )));
        }
    }
    Ok(out)
}

fn bib_author_to_json(author: &BibAuthor) -> Value {
    json!({
        "first": author.first,
        "middle": author.middle,
        "last": author.last,
        "corporate": author.corporate,
    })
}

fn bib_source_to_json(source: &BibSource) -> Value {
    json!({
        "tag": source.tag,
        "sourceType": source.source_type.as_ooxml_str(),
        "title": source.title,
        "authors": source.authors.iter().map(bib_author_to_json).collect::<Vec<_>>(),
        "year": source.year,
        "publisher": source.publisher,
        "city": source.city,
        "journalName": source.journal_name,
        "volume": source.volume,
        "issue": source.issue,
        "pages": source.pages,
        "url": source.url,
        "doi": source.doi,
        "accessDate": source.access_date,
    })
}

fn parse_bib_author(val: &Value) -> Result<BibAuthor, CommandError> {
    let obj = val.as_object().ok_or_else(|| {
        CommandError::BadRequest("bibliography author must be an object".to_owned())
    })?;
    reject_unknown_keys(obj, &["first", "middle", "last", "corporate"])?;
    let corporate = opt_str(obj, "corporate")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    Ok(BibAuthor {
        first: opt_str(obj, "first")?.unwrap_or("").trim().to_owned(),
        middle: opt_str(obj, "middle")?.unwrap_or("").trim().to_owned(),
        last: opt_str(obj, "last")?.unwrap_or("").trim().to_owned(),
        corporate,
    })
}

fn parse_bib_authors(val: Option<&Value>) -> Result<Vec<BibAuthor>, CommandError> {
    let Some(raw) = val else {
        return Ok(Vec::new());
    };
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest("`authors` must be an array".to_owned()))?;
    if arr.len() > rocx_store::MAX_BIB_AUTHORS {
        return Err(CommandError::Rejected(StoreRejection::InvalidArgs(
            format!("authors exceed maximum of {}", rocx_store::MAX_BIB_AUTHORS),
        )));
    }
    arr.iter().map(parse_bib_author).collect()
}

fn parse_bib_source(map: &serde_json::Map<String, Value>) -> Result<BibSource, CommandError> {
    let tag = req_str(map, "tag")?.trim().to_owned();
    let source_type = match opt_str(map, "sourceType")? {
        None => BibSourceType::Book,
        Some(raw) => BibSourceType::from_ooxml_str(raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unsupported bibliography sourceType `{raw}`"))
        })?,
    };
    let authors = parse_bib_authors(map.get("authors"))?;
    let source = BibSource {
        tag,
        source_type,
        title: opt_str(map, "title")?.unwrap_or("").to_owned(),
        authors,
        year: opt_str(map, "year")?.unwrap_or("").to_owned(),
        publisher: opt_str(map, "publisher")?.unwrap_or("").to_owned(),
        city: opt_str(map, "city")?.unwrap_or("").to_owned(),
        journal_name: opt_str(map, "journalName")?.unwrap_or("").to_owned(),
        volume: opt_str(map, "volume")?.unwrap_or("").to_owned(),
        issue: opt_str(map, "issue")?.unwrap_or("").to_owned(),
        pages: opt_str(map, "pages")?.unwrap_or("").to_owned(),
        url: opt_str(map, "url")?.unwrap_or("").to_owned(),
        doi: opt_str(map, "doi")?.unwrap_or("").to_owned(),
        access_date: opt_str(map, "accessDate")?.unwrap_or("").to_owned(),
    };
    source.validate()?;
    Ok(source)
}

fn exec_bibliography_list_sources(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let bib = read_bibliography_from_package(session.package());
    let sources: Vec<Value> = bib.sources.values().map(bib_source_to_json).collect();
    Ok((
        false,
        json!({
            "selectedStyle": bib.selected_style.as_id_str(),
            "sources": sources,
        }),
    ))
}

fn exec_bibliography_upsert_source(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "tag",
            "sourceType",
            "title",
            "authors",
            "year",
            "publisher",
            "city",
            "journalName",
            "volume",
            "issue",
            "pages",
            "url",
            "doi",
            "accessDate",
        ],
    )?;
    let source = parse_bib_source(map)?;
    let tag = source.tag.clone();
    session.apply_lifecycle_op(
        &LifecycleOp::UpsertBibSource { source },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "tag": tag })))
}

fn exec_bibliography_delete_source(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["tag"])?;
    let tag = req_str(map, "tag")?.trim().to_owned();
    session.apply_lifecycle_op(
        &LifecycleOp::DeleteBibSource { tag: tag.clone() },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "deletedTag": tag })))
}

fn exec_bibliography_set_style(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["style"])?;
    let raw = req_str(map, "style")?;
    let style = CitationStyle::from_id_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unsupported citation style `{raw}`")))?;
    session.apply_lifecycle_op(
        &LifecycleOp::SetCitationStyle { style },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "selectedStyle": style.as_id_str() })))
}

fn exec_bibliography_insert_citation(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "paragraphId",
            "offset",
            "tag",
            "pages",
            "suppressAuthor",
            "suppressYear",
            "suppressTitle",
        ],
    )?;
    ensure_selection_editable(session)?;
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let paragraph_id = opt_node_id(map, "paragraphId")?.unwrap_or(ordered.start.paragraph_id);
    let offset =
        opt_usize(map, "offset")?.unwrap_or_else(|| u32_to_usize(ordered.start.utf16_offset));
    check_target_node_editable(session, &story, paragraph_id)?;

    let tag = req_str(map, "tag")?.trim().to_owned();
    let bib = read_bibliography_from_package(session.package());
    if !bib.sources.contains_key(&tag) {
        return Err(CommandError::Rejected(StoreRejection::InvalidArgs(
            format!("unknown bibliography source tag `{tag}`"),
        )));
    }
    let pages = opt_str(map, "pages")?
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    if let Some(ref p) = pages
        && (!is_xml_safe(p) || p.len() > rocx_store::MAX_BIB_FIELD_LEN)
    {
        return Err(CommandError::Rejected(StoreRejection::InvalidArgs(
            "invalid citation pages".to_owned(),
        )));
    }
    let suppress_author = opt_bool(map, "suppressAuthor")?.unwrap_or(false);
    let suppress_year = opt_bool(map, "suppressYear")?.unwrap_or(false);
    let suppress_title = opt_bool(map, "suppressTitle")?.unwrap_or(false);

    session.transact_story(
        story,
        [TreeDocOp::InsertCitation {
            paragraph_id,
            offset,
            tag: tag.clone(),
            pages,
            suppress_author,
            suppress_year,
            suppress_title,
        }],
        TransactionOptions::interactive(),
    )?;
    Ok((
        true,
        json!({
            "paragraphId": paragraph_id.0,
            "offset": offset,
            "tag": tag,
        }),
    ))
}

fn exec_bibliography_insert_bibliography(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["insertAfterParagraphId", "title"])?;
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

    let title = opt_str(map, "title")?.unwrap_or("Bibliography").to_owned();
    if !is_xml_safe(&title) || title.len() > rocx_store::MAX_BIB_FIELD_LEN {
        return Err(CommandError::Rejected(StoreRejection::InvalidArgs(
            "invalid bibliography title".to_owned(),
        )));
    }
    let layout = session.ensure_print_layout_arc()?;
    let bib = read_bibliography_from_package(session.package());
    let entries = format_bibliography_entries_from_store(&bib, &layout.cited_tags);

    let change = session.transact_story(
        StoryScope::Body,
        [TreeDocOp::InsertBibliography {
            insert_after_paragraph_id,
            title,
            entries,
        }],
        TransactionOptions::interactive(),
    )?;
    let bib_id = change.created_nodes.iter().copied().find(|&id| {
        find_element_in_part(session.package().main_part(), id).is_some_and(|e| e.is_wml("sdt"))
    });
    Ok((true, json!({ "bibliographyId": bib_id.map(|id| id.0) })))
}

fn exec_bibliography_update_bibliography(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["bibliographyId"])?;
    ensure_selection_editable(session)?;
    let target_id = opt_node_id(map, "bibliographyId")?;

    let layout = session.ensure_print_layout_arc()?;
    let bib = read_bibliography_from_package(session.package());
    let mut ops = Vec::new();
    if let Some(bibliography_id) = target_id {
        let entries = format_bibliography_entries_from_store(&bib, &layout.cited_tags);
        ops.push(TreeDocOp::ReplaceBibliographyResult {
            bibliography_id,
            entries,
        });
    } else {
        let mut covered = BTreeSet::new();
        let pkg = session.package();
        let target = PartUpdateTarget {
            pkg,
            part_id: pkg.main_part_id(),
            part: pkg.main_part(),
            index: session.store().body().index(),
        };
        collect_bibliography_sdt_ops(&target, &bib, &layout.cited_tags, &mut ops, &mut covered);
    }

    if ops.is_empty() {
        return Ok((false, json!({ "updatedCount": 0 })));
    }
    let updated_count = ops.len();
    session.transact_story(StoryScope::Body, ops, TransactionOptions::interactive())?;
    Ok((true, json!({ "updatedCount": updated_count })))
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{CommandId, ControlErrorCode, ResourceLimits};
    use rocx_layout::CaretPosition;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        NoteKind, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlNode, OoxmlPackage,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, StoryScope, WML_NS,
        write_zip_deterministic,
    };
    use serde_json::json;

    use crate::commands::{CommandOutcome, CommandRequest};
    use crate::error::CommandError;
    use crate::selection::DocumentSelection;
    use crate::session::{EditorSession, SessionConfig};

    const TINY_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";

    fn cmd(name: &str) -> CommandId {
        CommandId::new(name).expect("valid cmd")
    }

    fn exec(
        s: &mut EditorSession,
        name: &str,
        params: serde_json::Value,
    ) -> Result<CommandOutcome, CommandError> {
        s.execute_command(CommandRequest::new(cmd(name), params))
    }

    fn blank_session() -> EditorSession {
        EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
            .expect("blank")
    }

    #[test]
    fn table_commands_cover_insert_row_col_merge_split_styling_and_errors() {
        let mut s = blank_session();
        assert!(exec(&mut s, "table.insert", json!({ "rows": 0, "cols": 2 })).is_err());
        assert!(exec(&mut s, "table.insert", json!({ "rows": 2, "cols": 64 })).is_err());
        assert!(exec(&mut s, "table.insertRow", json!({})).is_err());
        assert!(exec(&mut s, "table.mergeCells", json!({})).is_err());

        let tbl = exec(
            &mut s,
            "table.insert",
            json!({ "rows": 2, "cols": 2, "columnWidthsTwips": [2400, 2400] }),
        )
        .expect("table insert");
        let tbl_id = tbl.data["tableId"].as_u64().unwrap();
        let part_id = s.package().main_part_id().clone();
        let tbl_elem = rocx_store::ops::find_element_in_part(
            s.package().main_part(),
            rocx_contracts::NodeId(tbl_id),
        )
        .unwrap();
        let mut tc_ids = Vec::new();
        let first_p = super::first_paragraph_inside(tbl_elem).unwrap();
        super::collect_table_cell_ids(tbl_elem, &mut tc_ids);
        s.set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id,
                paragraph_id: first_p,
                utf16_offset: 0,
            },
        ))
        .unwrap();

        exec(&mut s, "table.insertRow", json!({ "after": true })).unwrap();
        exec(
            &mut s,
            "table.insertColumn",
            json!({ "after": true, "widthTwips": 1440 }),
        )
        .unwrap();
        exec(
            &mut s,
            "table.columnWidths",
            json!({ "widthsTwips": [1800, 1800, 1440] }),
        )
        .unwrap();
        exec(&mut s, "table.cellFill", json!({ "fillHex": "DDEBF7" })).unwrap();
        exec(&mut s, "table.cellFill", json!({ "fillHex": "clear" })).unwrap();
        exec(&mut s, "table.cellAlign", json!({ "align": "center" })).unwrap();
        assert!(exec(&mut s, "table.cellAlign", json!({ "align": "diagonal" })).is_err());
        exec(
            &mut s,
            "table.cellBorders",
            json!({ "borders": [{ "edge": "top", "val": "single", "sizeEighthsPt": 8, "color": "112233" }] }),
        )
        .unwrap();
        exec(
            &mut s,
            "table.properties",
            json!({ "alignment": "center", "widthTwips": 5040, "headerRowCount": 1 }),
        )
        .unwrap();
        assert!(exec(&mut s, "table.properties", json!({ "alignment": "middle" })).is_err());
        let tbl_elem_now = rocx_store::ops::find_element_in_part(
            s.package().main_part(),
            rocx_contracts::NodeId(tbl_id),
        )
        .unwrap();
        let mut live_tcs = Vec::new();
        super::collect_table_cell_ids(tbl_elem_now, &mut live_tcs);
        exec(
            &mut s,
            "table.mergeCells",
            json!({ "cellIds": [live_tcs[0], live_tcs[1]] }),
        )
        .unwrap();
        exec(
            &mut s,
            "table.splitCell",
            json!({ "cellId": live_tcs[0].0, "rows": 1, "cols": 2 }),
        )
        .unwrap();
        assert!(
            exec(
                &mut s,
                "table.splitCell",
                json!({ "cellId": live_tcs[0].0, "rows": 0, "cols": 2 })
            )
            .is_err()
        );
        let tbl_elem_after = rocx_store::ops::find_element_in_part(
            s.package().main_part(),
            rocx_contracts::NodeId(tbl_id),
        )
        .unwrap();
        let live_p = super::first_paragraph_inside(tbl_elem_after).unwrap();
        let part_id2 = s.package().main_part_id().clone();
        s.set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id2,
                paragraph_id: live_p,
                utf16_offset: 0,
            },
        ))
        .unwrap();
        exec(&mut s, "table.deleteRow", json!({})).unwrap();
        exec(
            &mut s,
            "table.deleteColumn",
            json!({ "tableId": tbl_id, "colIndex": 0 }),
        )
        .unwrap();
    }

    #[test]
    fn links_bookmarks_fields_equations_watermarks_headers_and_notes() {
        let mut s = blank_session();
        exec(
            &mut s,
            "edit.insertText",
            json!({ "text": "Hello link world" }),
        )
        .unwrap();
        assert_eq!(
            exec(
                &mut s,
                "insert.hyperlink",
                json!({ "url": "javascript:alert(1)", "start": 0, "end": 5 })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::Rejected
        );
        exec(
            &mut s,
            "insert.hyperlink",
            json!({ "url": "https://example.org", "start": 6, "end": 10 }),
        )
        .unwrap();
        exec(&mut s, "insert.removeHyperlink", json!({})).unwrap();
        assert!(exec(&mut s, "insert.removeHyperlink", json!({})).is_err());

        exec(
            &mut s,
            "insert.bookmark",
            json!({ "name": "sec_one", "start": 0, "end": 4 }),
        )
        .unwrap();
        exec(
            &mut s,
            "insert.deleteBookmark",
            json!({ "name": "sec_one" }),
        )
        .unwrap();

        exec(&mut s, "insert.pageField", json!({ "kind": "page" })).unwrap();
        exec(&mut s, "insert.pageField", json!({ "kind": "numPages" })).unwrap();
        exec(
            &mut s,
            "insert.pageField",
            json!({ "kind": "sectionPages" }),
        )
        .unwrap();
        assert!(exec(&mut s, "insert.pageField", json!({ "kind": "unknown" })).is_err());

        assert!(exec(&mut s, "insert.equation", json!({})).is_err());
        let eq = exec(&mut s, "insert.equation", json!({ "linearText": "a+b=c" })).unwrap();
        let eq_id = eq.data["equationId"].as_u64().unwrap();
        exec(
            &mut s,
            "insert.removeEquation",
            json!({ "equationId": eq_id }),
        )
        .unwrap();

        exec(&mut s, "insert.toc", json!({})).unwrap();
        exec(&mut s, "insert.footnote", json!({ "text": "Foot" })).unwrap();
        exec(&mut s, "insert.endnote", json!({ "text": "End" })).unwrap();
        exec(
            &mut s,
            "insert.watermark",
            json!({ "kind": "text", "text": "DRAFT", "colorHex": "AA0000" }),
        )
        .unwrap();
        exec(&mut s, "insert.watermark", json!({ "kind": "none" })).unwrap();
        assert!(exec(&mut s, "insert.watermark", json!({ "kind": "bad" })).is_err());

        exec(
            &mut s,
            "insert.headerFooter",
            json!({ "action": "create", "kind": "header", "type": "first" }),
        )
        .unwrap();
        exec(
            &mut s,
            "insert.headerFooter",
            json!({ "action": "setOptions", "differentFirstPage": true }),
        )
        .unwrap();
        assert!(exec(&mut s, "insert.headerFooter", json!({ "action": "bogus" })).is_err());

        // Notes story context disallows TOC and nested footnote insertion.
        let notes_scope = StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        };
        let notes_part = super::story_part(s.package(), &notes_scope).expect("footnotes part");
        let note_p = crate::commands::collect_story_paragraphs(notes_part)[0];
        s.set_selection(DocumentSelection::collapsed(
            notes_scope,
            CaretPosition {
                part_id: notes_part.part_id.clone(),
                paragraph_id: note_p,
                utf16_offset: 0,
            },
        ))
        .unwrap();
        assert!(!s.can_execute(&cmd("insert.toc")).enabled);
        assert!(!s.can_execute(&cmd("insert.footnote")).enabled);
        assert!(exec(&mut s, "insert.toc", json!({})).is_err());
        assert!(exec(&mut s, "insert.footnote", json!({ "text": "bad" })).is_err());
    }

    #[test]
    fn sdt_legacy_forms_and_image_operations_cover_edge_cases() {
        let mut s = blank_session();
        assert!(!s.can_execute(&cmd("insert.setContentControlValue")).enabled);
        assert!(
            exec(
                &mut s,
                "insert.setContentControlValue",
                json!({ "value": "x" })
            )
            .is_err()
        );
        exec(&mut s, "edit.insertText", json!({ "text": "Field" })).unwrap();
        let sdt = exec(
            &mut s,
            "insert.contentControl",
            json!({ "kind": "checkbox", "checked": false, "inline": true, "alias": "Approve" }),
        )
        .unwrap();
        let sdt_id = sdt.data["sdtId"].as_u64().unwrap();
        exec(
            &mut s,
            "insert.setContentControlValue",
            json!({ "sdtId": sdt_id, "checked": true }),
        )
        .unwrap();

        assert!(!s.can_execute(&cmd("image.resize")).enabled);
        assert!(exec(&mut s, "image.insert", json!({ "bytesBase64": "!!!" })).is_err());
        let img = exec(
            &mut s,
            "image.insert",
            json!({
                "bytesBase64": TINY_PNG_B64,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400,
                "anchor": { "mode": "square", "relativeFromH": "column", "offsetXEmu": 1000, "relativeFromV": "paragraph", "offsetYEmu": 2000 }
            }),
        )
        .unwrap();
        let did = img.data["drawingId"].as_u64().unwrap();
        exec(
            &mut s,
            "image.resize",
            json!({ "drawingId": did, "widthEmu": 1_828_800, "heightEmu": 914_400 }),
        )
        .unwrap();
        exec(
            &mut s,
            "image.position",
            json!({ "drawingId": did, "relativeFromH": "page", "alignH": "center" }),
        )
        .unwrap();
        exec(
            &mut s,
            "image.crop",
            json!({ "drawingId": did, "left": 5000, "top": 0, "right": 5000, "bottom": 0 }),
        )
        .unwrap();
        exec(
            &mut s,
            "image.wrap",
            json!({ "drawingId": did, "mode": "tight", "wrapText": "largest" }),
        )
        .unwrap();
        assert!(
            exec(
                &mut s,
                "image.metadata",
                json!({ "drawingId": did, "hyperlink": "javascript:alert(1)" })
            )
            .is_err()
        );
        exec(
            &mut s,
            "image.metadata",
            json!({ "drawingId": did, "name": "Logo", "altText": "Alt", "hyperlink": "https://example.org" }),
        )
        .unwrap();
        exec(
            &mut s,
            "image.transform",
            json!({ "drawingId": did, "rotation60k": 5_400_000, "flipH": true }),
        )
        .unwrap();
        exec(&mut s, "image.delete", json!({ "drawingId": did })).unwrap();

        // Legacy form fields loaded from package XML.
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p>
                  <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:checkBox><w:checked w:val="0"/></w:checkBox></w:ffData></w:fldChar></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:ddList><w:listEntry w:val="A"/><w:listEntry w:val="B"/></w:ddList></w:ffData></w:fldChar></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                  <w:r><w:fldChar w:fldCharType="begin"><w:ffData><w:textInput><w:default w:val="hi"/></w:textInput></w:ffData></w:fldChar></w:r>
                  <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .unwrap();
        let form_pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut form_s =
            EditorSession::from_package(form_pkg, None, SessionConfig::default()).unwrap();
        let mut fld_ids = Vec::new();
        fn collect_flds(el: &OoxmlElement, out: &mut Vec<u64>) {
            if el.is_wml("fldChar") && el.wml_attr("fldCharType") == Some("begin") {
                out.push(el.id.0);
            }
            for ch in &el.children {
                if let OoxmlNode::Element(ce) = ch {
                    collect_flds(ce, out);
                }
            }
        }
        collect_flds(&form_s.package().main_part().root, &mut fld_ids);
        assert_eq!(fld_ids.len(), 3);
        exec(
            &mut form_s,
            "insert.legacyCheckbox",
            json!({ "fldCharId": fld_ids[0], "checked": true }),
        )
        .unwrap();
        exec(
            &mut form_s,
            "insert.legacyDropdown",
            json!({ "fldCharId": fld_ids[1], "selectedIndex": 1 }),
        )
        .unwrap();
        exec(
            &mut form_s,
            "insert.legacyTextDefault",
            json!({ "fldCharId": fld_ids[2], "defaultText": "Updated" }),
        )
        .unwrap();
    }

    fn png_crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for &b in data {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    fn push_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], payload: &[u8]) {
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(chunk_type);
        out.extend_from_slice(payload);
        let crc = png_crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    fn make_png_header_bytes(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(64);
        out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
        let mut ihdr = [0u8; 13];
        ihdr[..4].copy_from_slice(&width.to_be_bytes());
        ihdr[4..8].copy_from_slice(&height.to_be_bytes());
        ihdr[8] = 8;
        ihdr[9] = 2;
        push_png_chunk(&mut out, b"IHDR", &ihdr);
        push_png_chunk(
            &mut out,
            b"IDAT",
            &[0x78, 0x9C, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01],
        );
        push_png_chunk(&mut out, b"IEND", &[]);
        out
    }

    fn read_extent_emu(s: &EditorSession, drawing_id: u64) -> (i64, i64) {
        let drw = rocx_store::ops::find_element_in_part(
            s.package().main_part(),
            rocx_contracts::NodeId(drawing_id),
        )
        .expect("drawing exists");
        let mut stack = vec![drw];
        while let Some(el) = stack.pop() {
            if el.local_name.as_ref() == "extent" {
                let cx = el
                    .attr(&rocx_store::XmlNamespace::None, "cx")
                    .and_then(|v| v.parse::<i64>().ok())
                    .expect("cx attribute");
                let cy = el
                    .attr(&rocx_store::XmlNamespace::None, "cy")
                    .and_then(|v| v.parse::<i64>().ok())
                    .expect("cy attribute");
                return (cx, cy);
            }
            for ch in &el.children {
                if let OoxmlNode::Element(ce) = ch {
                    stack.push(ce);
                }
            }
        }
        panic!("missing extent element in drawing");
    }

    fn drawing_part_xml(s: &EditorSession) -> String {
        String::from_utf8(
            rocx_store::serialize_ooxml_part(s.package().main_part()).expect("serialize main part"),
        )
        .expect("utf8 xml")
    }

    #[test]
    fn image_insert_uses_natural_proportions_and_fits_document_setup() {
        // (a) Small 200x100 PNG at 96 DPI -> 150pt x 75pt -> 1_905_000 x 952_500 EMU.
        let mut s = blank_session();
        let small = exec(
            &mut s,
            "image.insert",
            json!({
                "bytes": make_png_header_bytes(200, 100),
                "contentType": "image/png",
            }),
        )
        .unwrap();
        let small_id = small.data["drawingId"].as_u64().unwrap();
        assert_eq!(small.data["widthEmu"].as_i64(), Some(1_905_000));
        assert_eq!(small.data["heightEmu"].as_i64(), Some(952_500));
        assert_eq!(read_extent_emu(&s, small_id), (1_905_000, 952_500));

        // (b) Wide 2400x1200 PNG fits US Letter portrait content width (468pt x 234pt).
        let wide = exec(
            &mut s,
            "image.insert",
            json!({
                "bytes": make_png_header_bytes(2400, 1200),
                "contentType": "image/png",
            }),
        )
        .unwrap();
        assert_eq!(wide.data["widthEmu"].as_i64(), Some(5_943_600));
        assert_eq!(wide.data["heightEmu"].as_i64(), Some(2_971_800));

        // (c) Landscape with narrow 0.5" margins -> 720pt width x 540pt height -> 720pt x 360pt.
        exec(
            &mut s,
            "section.orientation",
            json!({ "orientation": "landscape" }),
        )
        .unwrap();
        exec(
            &mut s,
            "section.margins",
            json!({ "topTwips": 720, "rightTwips": 720, "bottomTwips": 720, "leftTwips": 720 }),
        )
        .unwrap();
        let landscape_wide = exec(
            &mut s,
            "image.insert",
            json!({
                "bytes": make_png_header_bytes(2400, 1200),
                "contentType": "image/png",
            }),
        )
        .unwrap();
        assert_eq!(landscape_wide.data["widthEmu"].as_i64(), Some(9_144_000));
        assert_eq!(landscape_wide.data["heightEmu"].as_i64(), Some(4_572_000));

        // (d) Tall 600x2400 PNG clamps to US Letter portrait margin height (648pt -> 162pt x 648pt).
        let mut tall_s = blank_session();
        let tall = exec(
            &mut tall_s,
            "image.insert",
            json!({
                "bytes": make_png_header_bytes(600, 2400),
                "contentType": "image/png",
            }),
        )
        .unwrap();
        assert_eq!(tall.data["widthEmu"].as_i64(), Some(2_057_400));
        assert_eq!(tall.data["heightEmu"].as_i64(), Some(8_229_600));

        // (e) SVG preserves intrinsic 2:1 aspect ratio.
        let svg = exec(
            &mut tall_s,
            "image.insert",
            json!({
                "bytes": br#"<svg xmlns="http://www.w3.org/2000/svg" width="300" height="150"></svg>"#.to_vec(),
                "contentType": "image/svg+xml",
            }),
        )
        .unwrap();
        let svg_w = svg.data["widthEmu"].as_i64().unwrap();
        let svg_h = svg.data["heightEmu"].as_i64().unwrap();
        assert_eq!(svg_w, svg_h * 2);

        // (f) Explicit widthEmu alone preserves image aspect ratio.
        let partial = exec(
            &mut tall_s,
            "image.insert",
            json!({
                "bytes": make_png_header_bytes(200, 100),
                "contentType": "image/png",
                "widthEmu": 1_000_000,
            }),
        )
        .unwrap();
        assert_eq!(partial.data["widthEmu"].as_i64(), Some(1_000_000));
        assert_eq!(partial.data["heightEmu"].as_i64(), Some(500_000));

        // (g) Unreadable stub bytes fall back to 1in x 1in square.
        let fallback = exec(
            &mut tall_s,
            "image.insert",
            json!({
                "bytes": b"stub-unreadable".to_vec(),
                "contentType": "image/png",
            }),
        )
        .unwrap();
        assert_eq!(fallback.data["widthEmu"].as_i64(), Some(914_400));
        assert_eq!(fallback.data["heightEmu"].as_i64(), Some(914_400));
    }

    #[test]
    fn image_opacity_sets_alpha_and_coalesces_history_group() {
        let mut s = blank_session();
        let img = exec(
            &mut s,
            "image.insert",
            json!({
                "bytes": make_png_header_bytes(100, 100),
                "contentType": "image/png",
            }),
        )
        .unwrap();
        let did = img.data["drawingId"].as_u64().unwrap();

        exec(
            &mut s,
            "image.opacity",
            json!({ "drawingId": did, "opacityPct": 50.0, "historyGroup": 42 }),
        )
        .unwrap();
        exec(
            &mut s,
            "image.opacity",
            json!({ "drawingId": did, "opacity1000": 75_000, "historyGroup": 42 }),
        )
        .unwrap();
        let xml = drawing_part_xml(&s);
        assert!(xml.contains(r#"amt="75000""#));

        // Both opacity updates in historyGroup 42 undo in a single step.
        exec(&mut s, "edit.undo", json!({})).unwrap();
        assert!(!drawing_part_xml(&s).contains("alphaModFix"));

        exec(
            &mut s,
            "image.opacity",
            json!({ "drawingId": did, "opacityPct": 40 }),
        )
        .unwrap();
        assert!(drawing_part_xml(&s).contains(r#"amt="40000""#));

        exec(
            &mut s,
            "image.opacity",
            json!({ "drawingId": did, "opacityPct": 100 }),
        )
        .unwrap();
        assert!(!drawing_part_xml(&s).contains("alphaModFix"));

        assert_eq!(
            exec(
                &mut s,
                "image.opacity",
                json!({ "drawingId": did, "opacityPct": 101 })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::BadRequest
        );
        assert_eq!(
            exec(&mut s, "image.opacity", json!({ "drawingId": did }))
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::BadRequest
        );
    }

    #[test]
    fn image_replace_updates_media_and_respects_preserve_size() {
        let mut s = blank_session();
        let img = exec(
            &mut s,
            "image.insert",
            json!({
                "bytes": make_png_header_bytes(200, 100),
                "contentType": "image/png",
            }),
        )
        .unwrap();
        let did = img.data["drawingId"].as_u64().unwrap();
        exec(
            &mut s,
            "image.crop",
            json!({ "drawingId": did, "left": 10_000, "top": 0, "right": 10_000, "bottom": 0 }),
        )
        .unwrap();
        exec(
            &mut s,
            "image.resize",
            json!({ "drawingId": did, "widthEmu": 3_810_000, "heightEmu": 1_905_000 }),
        )
        .unwrap();

        let replacement_bytes = make_png_header_bytes(400, 400);
        exec(
            &mut s,
            "image.replace",
            json!({
                "drawingId": did,
                "bytes": replacement_bytes,
                "contentType": "image/png",
                "preserveSize": false,
            }),
        )
        .unwrap();
        assert_eq!(read_extent_emu(&s, did), (3_810_000, 3_810_000));
        let xml_after = drawing_part_xml(&s);
        assert!(
            !xml_after.contains(r#"l="10000""#),
            "crop should be reset when preserveSize is false"
        );
        assert!(
            s.package()
                .raw_parts()
                .values()
                .any(|b| b == &replacement_bytes)
        );

        // Replacing with preserveSize: true keeps exact frame dimensions.
        let wide_bytes = make_png_header_bytes(200, 100);
        exec(
            &mut s,
            "image.replace",
            json!({
                "drawingId": did,
                "bytes": wide_bytes,
                "contentType": "image/png",
                "preserveSize": true,
            }),
        )
        .unwrap();
        assert_eq!(read_extent_emu(&s, did), (3_810_000, 3_810_000));

        // Confined sandbox rejects reading outside path.
        let allowed_dir = std::env::temp_dir().join("rocx_cmd_img_replace_allowed");
        let outside_dir = std::env::temp_dir().join("rocx_cmd_img_replace_outside");
        let _ = std::fs::create_dir_all(&allowed_dir);
        let _ = std::fs::create_dir_all(&outside_dir);
        let outside_img = outside_dir.join("outside.png");
        std::fs::write(&outside_img, &wide_bytes).unwrap();
        s.set_sandbox(crate::PathSandbox::confined(
            vec![allowed_dir.clone()],
            vec![],
        ));
        let err = exec(
            &mut s,
            "image.replace",
            json!({
                "drawingId": did,
                "path": outside_img.to_string_lossy(),
            }),
        )
        .expect_err("sandbox must block outside path");
        assert!(matches!(err, CommandError::SandboxViolation(_)));
        let _ = std::fs::remove_dir_all(&allowed_dir);
        let _ = std::fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn image_wrap_supports_behind_text_and_clears_behind_doc() {
        let mut s = blank_session();
        let img = exec(
            &mut s,
            "image.insert",
            json!({
                "bytes": make_png_header_bytes(100, 100),
                "contentType": "image/png",
            }),
        )
        .unwrap();
        let did = img.data["drawingId"].as_u64().unwrap();

        exec(
            &mut s,
            "image.wrap",
            json!({ "drawingId": did, "mode": "behindText" }),
        )
        .unwrap();
        let xml_behind = drawing_part_xml(&s);
        assert!(xml_behind.contains("wrapNone"));
        assert!(xml_behind.contains(r#"behindDoc="1""#));

        exec(
            &mut s,
            "image.wrap",
            json!({ "drawingId": did, "mode": "inFrontOfText" }),
        )
        .unwrap();
        let xml_front = drawing_part_xml(&s);
        assert!(xml_front.contains("wrapNone"));
        assert!(xml_front.contains(r#"behindDoc="0""#));

        exec(
            &mut s,
            "image.wrap",
            json!({ "drawingId": did, "mode": "behindText" }),
        )
        .unwrap();
        exec(
            &mut s,
            "image.wrap",
            json!({ "drawingId": did, "mode": "square" }),
        )
        .unwrap();
        let xml_square = drawing_part_xml(&s);
        assert!(xml_square.contains("wrapSquare"));
        assert!(xml_square.contains(r#"behindDoc="0""#));
    }

    #[test]
    fn image_crop_supports_atomic_resize_and_position_with_single_undo() {
        let mut s = blank_session();
        let img = exec(
            &mut s,
            "image.insert",
            json!({
                "bytes": make_png_header_bytes(200, 100),
                "contentType": "image/png",
                "widthEmu": 1_270_000,
                "heightEmu": 762_000,
                "anchor": {
                    "mode": "square",
                    "relativeFromH": "page",
                    "offsetXEmu": 1_270_000,
                    "relativeFromV": "page",
                    "offsetYEmu": 1_524_000,
                }
            }),
        )
        .unwrap();
        let did = img.data["drawingId"].as_u64().unwrap();

        // Providing widthEmu without heightEmu must be rejected as BadRequest.
        let bad = exec(
            &mut s,
            "image.crop",
            json!({
                "drawingId": did,
                "left": 25_000,
                "top": 0,
                "right": 0,
                "bottom": 0,
                "widthEmu": 952_500,
            }),
        )
        .expect_err("partial resize dimensions rejected");
        assert_eq!(bad.control_error_code(), ControlErrorCode::BadRequest);

        // Providing full crop + resize + position commits atomically and reverts in one undo.
        exec(
            &mut s,
            "image.crop",
            json!({
                "drawingId": did,
                "left": 25_000,
                "top": 0,
                "right": 0,
                "bottom": 0,
                "widthEmu": 952_500,
                "heightEmu": 762_000,
                "position": {
                    "relativeFromH": "page",
                    "offsetXEmu": 1_587_500,
                    "relativeFromV": "page",
                    "offsetYEmu": 1_524_000,
                }
            }),
        )
        .unwrap();
        assert_eq!(read_extent_emu(&s, did), (952_500, 762_000));
        let xml_cropped = drawing_part_xml(&s);
        assert!(xml_cropped.contains(r#"l="25000""#));
        assert!(xml_cropped.contains("<wp:posOffset>1587500</wp:posOffset>"));

        exec(&mut s, "edit.undo", json!({})).unwrap();
        assert_eq!(read_extent_emu(&s, did), (1_270_000, 762_000));
        let xml_undone = drawing_part_xml(&s);
        assert!(!xml_undone.contains(r#"l="25000""#));
        assert!(xml_undone.contains("<wp:posOffset>1270000</wp:posOffset>"));
    }

    #[test]
    fn picture_watermark_respects_scale_pct_and_auto() {
        let png = make_png_header_bytes(100, 100);
        let extract_style = |scale: serde_json::Value| -> String {
            let mut s = blank_session();
            exec(
                &mut s,
                "insert.watermark",
                json!({
                    "kind": "picture",
                    "bytes": png,
                    "contentType": "image/png",
                    "washout": true,
                    "scalePct": scale,
                }),
            )
            .expect("insert picture watermark");
            let hdr_id = rocx_contracts::PartId::new("word/header1.xml").unwrap();
            let hdr = s.package().part(&hdr_id).expect("header1.xml");
            String::from_utf8(rocx_store::serialize_ooxml_part(hdr).unwrap()).unwrap()
        };

        let xml_50 = extract_style(json!(50));
        let xml_200 = extract_style(json!(200));
        let xml_auto = extract_style(json!("auto"));

        assert!(
            xml_50.contains("width:234pt;height:234pt"),
            "50% must scale to 234pt: {xml_50}"
        );
        assert!(
            xml_200.contains("width:936pt;height:936pt"),
            "200% must scale to 936pt: {xml_200}"
        );
        assert!(
            xml_auto.contains("width:468pt;height:468pt"),
            "auto must keep 468pt: {xml_auto}"
        );
        assert_ne!(xml_50, xml_200);
    }

    fn verify_table_row_height_roundtrip_and_undo(s: &mut EditorSession) {
        exec(s, "table.insert", json!({ "rows": 2, "cols": 2 })).unwrap();
        exec(
            s,
            "table.rowHeight",
            json!({ "heightTwips": 720, "rule": "exact" }),
        )
        .unwrap();
        let xml_exact =
            String::from_utf8(rocx_store::serialize_ooxml_part(s.package().main_part()).unwrap())
                .unwrap();
        assert!(
            xml_exact.contains(r#"<w:trHeight w:hRule="exact" w:val="720"/>"#),
            "{xml_exact}"
        );

        exec(
            s,
            "table.rowHeight",
            json!({ "heightTwips": 900, "rule": "atLeast" }),
        )
        .unwrap();
        let xml_at_least =
            String::from_utf8(rocx_store::serialize_ooxml_part(s.package().main_part()).unwrap())
                .unwrap();
        assert!(
            xml_at_least.contains(r#"<w:trHeight w:hRule="atLeast" w:val="900"/>"#),
            "{xml_at_least}"
        );

        exec(
            s,
            "table.rowHeight",
            json!({ "heightPt": 24.0, "rule": "auto" }),
        )
        .unwrap();
        let xml_auto =
            String::from_utf8(rocx_store::serialize_ooxml_part(s.package().main_part()).unwrap())
                .unwrap();
        assert!(
            xml_auto.contains(r#"<w:trHeight w:hRule="auto" w:val="480"/>"#),
            "{xml_auto}"
        );
        assert!(exec(s, "table.rowHeight", json!({})).is_err());
        assert!(
            exec(
                s,
                "table.rowHeight",
                json!({ "heightTwips": 720, "heightPt": 36.0 })
            )
            .is_err()
        );
        assert!(exec(s, "table.rowHeight", json!({ "rule": "bogus" })).is_err());
        for bad_twips in [-1, 31_681] {
            let err = exec(
                s,
                "table.rowHeight",
                json!({ "heightTwips": bad_twips, "rule": "exact" }),
            )
            .expect_err("out-of-range heightTwips must return BadRequest");
            assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
        }

        exec(
            s,
            "table.rowHeight",
            json!({ "heightTwips": null, "rule": null }),
        )
        .unwrap();
        let xml_cleared =
            String::from_utf8(rocx_store::serialize_ooxml_part(s.package().main_part()).unwrap())
                .unwrap();
        assert!(!xml_cleared.contains("<w:trHeight"), "{xml_cleared}");

        exec(s, "edit.undo", json!({})).unwrap();
        let xml_undone =
            String::from_utf8(rocx_store::serialize_ooxml_part(s.package().main_part()).unwrap())
                .unwrap();
        assert!(xml_undone.contains(r#"w:val="480""#), "{xml_undone}");
    }

    fn verify_edit_move_range_atomic_undo_redo(edit_s: &mut EditorSession) {
        exec(edit_s, "edit.insertText", json!({ "text": "Hello Bold" })).unwrap();
        exec(edit_s, "edit.splitParagraph", json!({})).unwrap();
        exec(edit_s, "edit.insertText", json!({ "text": "Target: " })).unwrap();

        let body_paras = crate::commands::collect_story_paragraphs(edit_s.package().main_part());
        assert_eq!(body_paras.len(), 2);
        let p0 = body_paras[0];
        let p1 = body_paras[1];
        let part_id = edit_s.package().main_part_id().clone();
        edit_s
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 6,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: p0,
                        utf16_offset: 10,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        exec(edit_s, "text.bold", json!({ "value": true })).unwrap();

        let overlap_err = exec(
            edit_s,
            "edit.moveRange",
            json!({
                "sourceStartParagraphId": p0.0,
                "sourceStartOffset": 6,
                "sourceEndParagraphId": p0.0,
                "sourceEndOffset": 10,
                "targetParagraphId": p0.0,
                "targetOffset": 8,
                "copy": false
            }),
        )
        .expect_err("self-overlap must be rejected");
        assert_eq!(
            overlap_err.control_error_code(),
            ControlErrorCode::BadRequest
        );

        let move_res = exec(
            edit_s,
            "edit.moveRange",
            json!({
                "sourceStartParagraphId": p0.0,
                "sourceStartOffset": 6,
                "sourceEndParagraphId": p0.0,
                "sourceEndOffset": 10,
                "targetParagraphId": p1.0,
                "targetOffset": 8,
                "copy": false
            }),
        )
        .unwrap();
        assert!(move_res.changed);
        let p0_el =
            rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p0).unwrap();
        let p1_el =
            rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p1).unwrap();
        assert_eq!(rocx_store::project_final_paragraph_text(p0_el), "Hello ");
        assert_eq!(
            rocx_store::project_final_paragraph_text(p1_el),
            "Target: Bold"
        );
        let p1_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(edit_s.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(
            p1_xml.contains("<w:b/>"),
            "bold run formatting must be preserved: {p1_xml}"
        );

        exec(edit_s, "edit.undo", json!({})).unwrap();
        let p0_undo =
            rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p0).unwrap();
        let p1_undo =
            rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p1).unwrap();
        assert_eq!(
            rocx_store::project_final_paragraph_text(p0_undo),
            "Hello Bold"
        );
        assert_eq!(
            rocx_store::project_final_paragraph_text(p1_undo),
            "Target: "
        );

        exec(edit_s, "edit.redo", json!({})).unwrap();
        let p0_redo =
            rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p0).unwrap();
        let p1_redo =
            rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p1).unwrap();
        assert_eq!(rocx_store::project_final_paragraph_text(p0_redo), "Hello ");
        assert_eq!(
            rocx_store::project_final_paragraph_text(p1_redo),
            "Target: Bold"
        );

        let copy_res = exec(
            edit_s,
            "edit.moveRange",
            json!({
                "sourceStartParagraphId": p1.0,
                "sourceStartOffset": 8,
                "sourceEndParagraphId": p1.0,
                "sourceEndOffset": 12,
                "targetParagraphId": p0.0,
                "targetOffset": 6,
                "copy": true
            }),
        )
        .unwrap();
        assert!(copy_res.changed);
        let p0_copy =
            rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p0).unwrap();
        let p1_copy =
            rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p1).unwrap();
        assert_eq!(
            rocx_store::project_final_paragraph_text(p0_copy),
            "Hello Bold"
        );
        assert_eq!(
            rocx_store::project_final_paragraph_text(p1_copy),
            "Target: Bold"
        );

        exec(
            edit_s,
            "edit.moveRange",
            json!({
                "sourceStartParagraphId": p0.0,
                "sourceStartOffset": 0,
                "sourceEndParagraphId": p0.0,
                "sourceEndOffset": 6,
                "targetParagraphId": p0.0,
                "targetOffset": 10,
                "copy": false
            }),
        )
        .unwrap();
        let p0_fwd =
            rocx_store::ops::find_element_in_part(edit_s.package().main_part(), p0).unwrap();
        assert_eq!(
            rocx_store::project_final_paragraph_text(p0_fwd),
            "BoldHello "
        );
        exec(edit_s, "edit.undo", json!({})).unwrap();
        assert!(
            exec(
                edit_s,
                "edit.moveRange",
                json!({
                    "sourceStartParagraphId": p0.0,
                    "sourceStartOffset": 0,
                    "sourceEndParagraphId": p0.0,
                    "sourceEndOffset": 999,
                    "targetParagraphId": p1.0,
                    "targetOffset": 0
                })
            )
            .is_err()
        );
        assert!(
            exec(
                edit_s,
                "edit.moveRange",
                json!({
                    "sourceStartParagraphId": p0.0,
                    "targetParagraphId": p1.0,
                    "targetOffset": 0
                })
            )
            .is_err()
        );
    }

    #[test]
    fn table_row_height_and_edit_move_range_atomic_undo_redo() {
        let mut s = blank_session();
        verify_table_row_height_roundtrip_and_undo(&mut s);

        let mut edit_s = blank_session();
        verify_edit_move_range_atomic_undo_redo(&mut edit_s);

        let body_paras = crate::commands::collect_story_paragraphs(edit_s.package().main_part());
        let p0 = body_paras[0];
        let p1 = body_paras[1];
        exec(
            &mut edit_s,
            "review.setDocumentProtection",
            json!({ "edit": "readOnly", "enforced": true }),
        )
        .unwrap();
        let move_prot_err = exec(
            &mut edit_s,
            "edit.moveRange",
            json!({
                "sourceStartParagraphId": p0.0,
                "sourceStartOffset": 0,
                "sourceEndParagraphId": p0.0,
                "sourceEndOffset": 5,
                "targetParagraphId": p1.0,
                "targetOffset": 0,
                "copy": false
            }),
        )
        .expect_err("ReadOnly protection must reject edit.moveRange");
        assert!(matches!(
            move_prot_err,
            CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
        ));

        exec(
            &mut s,
            "review.setDocumentProtection",
            json!({ "edit": "readOnly", "enforced": true }),
        )
        .unwrap();
        let row_prot_err = exec(
            &mut s,
            "table.rowHeight",
            json!({ "heightTwips": 600, "rule": "exact" }),
        )
        .expect_err("ReadOnly protection must reject table.rowHeight");
        assert!(matches!(
            row_prot_err,
            CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
        ));
    }

    #[test]
    fn m14_forms_protection_and_multiparagraph_target_end_roundtrip() {
        // 1. Multi-paragraph moveRange across intermediate Forms-protected paragraph must reject.
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:sectPr><w:formProt w:val="0"/></w:sectPr></w:pPr><w:r><w:t>Sec1Open</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>Sec2Protected</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="4680"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>LockedRow</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>Sec3Protected</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec4Open</w:t></w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/></w:sectPr>
            </w:body></w:document>"#
        );
        let settings_xml = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut forms_s = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let paras = crate::commands::collect_story_paragraphs(forms_s.package().main_part());
        assert_eq!(paras.len(), 5);
        let p_open_start = paras[0];
        let p_open_end = paras[4];
        let part_id = forms_s.package().main_part_id().clone();
        forms_s
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: p_open_start,
                    utf16_offset: 0,
                },
            ))
            .unwrap();

        let move_forms_err = exec(
            &mut forms_s,
            "edit.moveRange",
            json!({
                "sourceStartParagraphId": p_open_start.0,
                "sourceStartOffset": 2,
                "sourceEndParagraphId": p_open_end.0,
                "sourceEndOffset": 4,
                "targetParagraphId": p_open_end.0,
                "targetOffset": 6,
                "copy": false
            }),
        )
        .expect_err("moveRange spanning intermediate Forms-protected paragraphs must reject");
        assert!(matches!(
            move_forms_err,
            CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
        ));

        // 2. Explicit rowId targeting a Forms-protected row from an unprotected caret must reject.
        fn find_first_tr(elem: &OoxmlElement) -> Option<rocx_contracts::NodeId> {
            if elem.is_wml("tr") {
                return Some(elem.id);
            }
            for child in &elem.children {
                if let Some(ce) = child.as_element()
                    && let Some(found) = find_first_tr(ce)
                {
                    return Some(found);
                }
            }
            None
        }
        let tbl_row_id = find_first_tr(&forms_s.package().main_part().root).expect("table row id");
        let row_forms_err = exec(
            &mut forms_s,
            "table.rowHeight",
            json!({ "rowId": tbl_row_id.0, "heightTwips": 720, "rule": "exact" }),
        )
        .expect_err("table.rowHeight with explicit Forms-protected rowId must reject");
        assert!(matches!(
            row_forms_err,
            CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
        ));

        // 3. Unprotected multi-paragraph moveRange with target_idx == end_idx roundtrip.
        let mut multi_s = blank_session();
        exec(
            &mut multi_s,
            "edit.insertText",
            json!({ "text": "Hello World" }),
        )
        .unwrap();
        exec(&mut multi_s, "edit.splitParagraph", json!({})).unwrap();
        exec(
            &mut multi_s,
            "edit.insertText",
            json!({ "text": "Foo Bar" }),
        )
        .unwrap();
        let mparas = crate::commands::collect_story_paragraphs(multi_s.package().main_part());
        assert_eq!(mparas.len(), 2);
        let mp0 = mparas[0];
        let mp1 = mparas[1];
        exec(
            &mut multi_s,
            "edit.moveRange",
            json!({
                "sourceStartParagraphId": mp0.0,
                "sourceStartOffset": 6,
                "sourceEndParagraphId": mp1.0,
                "sourceEndOffset": 4,
                "targetParagraphId": mp1.0,
                "targetOffset": 7,
                "copy": false
            }),
        )
        .unwrap();
        let after_paras = crate::commands::collect_story_paragraphs(multi_s.package().main_part());
        assert_eq!(after_paras.len(), 2);
        let ap0 =
            rocx_store::ops::find_element_in_part(multi_s.package().main_part(), after_paras[0])
                .unwrap();
        let ap1 =
            rocx_store::ops::find_element_in_part(multi_s.package().main_part(), after_paras[1])
                .unwrap();
        assert_eq!(
            rocx_store::project_final_paragraph_text(ap0),
            "Hello BarWorld"
        );
        assert_eq!(rocx_store::project_final_paragraph_text(ap1), "Foo ");
        exec(&mut multi_s, "edit.undo", json!({})).unwrap();
        let undo_p0 =
            rocx_store::ops::find_element_in_part(multi_s.package().main_part(), mp0).unwrap();
        let undo_p1 =
            rocx_store::ops::find_element_in_part(multi_s.package().main_part(), mp1).unwrap();
        assert_eq!(
            rocx_store::project_final_paragraph_text(undo_p0),
            "Hello World"
        );
        assert_eq!(rocx_store::project_final_paragraph_text(undo_p1), "Foo Bar");
    }

    fn assert_hf_navigation_and_slots(session: &mut EditorSession) {
        use crate::slots::{execute_slot, slot_state};

        exec(
            session,
            "insert.headerFooter",
            json!({ "action": "goToFooter" }),
        )
        .unwrap();
        let st_ftr = exec(session, "headerFooter.state", json!({})).unwrap();
        assert_eq!(st_ftr.data["activeKind"], "footer");
        assert_eq!(st_ftr.data["sectionIndex"], 0);

        exec(
            session,
            "insert.headerFooter",
            json!({ "action": "nextSection" }),
        )
        .unwrap();
        let st_sec1 = exec(session, "headerFooter.state", json!({})).unwrap();
        assert_eq!(st_sec1.data["activeKind"], "footer");
        assert_eq!(st_sec1.data["sectionIndex"], 1);
        assert!(slot_state(session, "headerFooter.linkToPrevious").active);

        exec(
            session,
            "insert.headerFooter",
            json!({ "action": "prevSection" }),
        )
        .unwrap();
        assert_eq!(
            exec(session, "headerFooter.state", json!({})).unwrap().data["sectionIndex"],
            0
        );

        exec(
            session,
            "insert.headerFooter",
            json!({ "action": "goToHeader" }),
        )
        .unwrap();
        assert_eq!(
            exec(session, "headerFooter.state", json!({})).unwrap().data["activeKind"],
            "header"
        );

        execute_slot(session, "headerFooter.headerDistance", Some(json!(600))).unwrap();
        execute_slot(session, "headerFooter.footerDistance", Some(json!(780))).unwrap();
        let st_step = exec(session, "headerFooter.state", json!({ "sectionIndex": 0 })).unwrap();
        assert_eq!(st_step.data["headerDistanceTwips"], 600);
        assert_eq!(st_step.data["footerDistanceTwips"], 780);
        assert!(!slot_state(session, "headerFooter.goToHeader").enabled);
        assert!(slot_state(session, "headerFooter.goToFooter").enabled);
        assert!(!slot_state(session, "headerFooter.prevSection").enabled);
        assert!(slot_state(session, "headerFooter.nextSection").enabled);
        assert!(!slot_state(session, "headerFooter.linkToPrevious").enabled);

        exec(
            session,
            "insert.headerFooter",
            json!({ "action": "nextSection" }),
        )
        .unwrap();
        assert!(slot_state(session, "headerFooter.linkToPrevious").enabled);
        assert!(slot_state(session, "headerFooter.linkToPrevious").active);
        execute_slot(session, "headerFooter.linkToPrevious", None).unwrap();
        assert!(!slot_state(session, "headerFooter.linkToPrevious").active);
        execute_slot(session, "headerFooter.linkToPrevious", None).unwrap();
        assert!(slot_state(session, "headerFooter.linkToPrevious").active);
    }

    #[test]
    fn header_footer_enter_navigate_distances_and_close_round_trip() {
        use crate::slots::{ContextKind, RIBBON_TABS, execute_slot, slot_state};

        let mut session = blank_session();
        exec(&mut session, "edit.insertText", json!({ "text": "Sec 1" })).unwrap();
        exec(&mut session, "section.pageBreak", json!({})).unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "Sec 2" })).unwrap();

        exec(
            &mut session,
            "insert.headerFooter",
            json!({
                "action": "enter",
                "kind": "header",
                "type": "default",
                "sectionIndex": 0,
                "createIfMissing": true
            }),
        )
        .unwrap();
        assert!(matches!(
            session.selection().story(),
            StoryScope::HeaderFooter { .. }
        ));

        let st = exec(&mut session, "headerFooter.state", json!({})).unwrap();
        assert_eq!(st.data["sectionCount"], 2);
        assert_eq!(st.data["sectionIndex"], 0);
        assert_eq!(st.data["activeKind"], "header");
        assert_eq!(st.data["activeType"], "default");
        assert_eq!(st.data["inHeaderFooter"], true);

        execute_slot(&mut session, "headerFooter.insertDate", None).unwrap();
        exec(
            &mut session,
            "insert.headerFooter",
            json!({
                "action": "setDistances",
                "sectionIndex": 0,
                "headerDistanceTwips": 500,
                "footerDistanceTwips": 850
            }),
        )
        .unwrap();
        let st_dist = exec(
            &mut session,
            "headerFooter.state",
            json!({ "sectionIndex": 0 }),
        )
        .unwrap();
        assert_eq!(st_dist.data["headerDistanceTwips"], 500);
        assert_eq!(st_dist.data["footerDistanceTwips"], 850);

        assert_hf_navigation_and_slots(&mut session);

        let hf_tab = RIBBON_TABS
            .iter()
            .find(|t| t.context == Some(ContextKind::HeaderFooter))
            .expect("headerFooter tab");
        assert_eq!(hf_tab.groups.len(), 5);

        exec(
            &mut session,
            "insert.headerFooter",
            json!({ "action": "close" }),
        )
        .unwrap();
        assert_eq!(session.selection().story(), &StoryScope::Body);
        assert!(!slot_state(&session, "headerFooter.close").enabled);
    }

    #[test]
    fn header_footer_set_distances_targets_empty_trailing_section_without_clobbering_section_one() {
        use rocx_store::{SectionBreakType, TransactionOptions, TreeDocOp};
        let mut session = blank_session();
        let p0 = session.store().body().index().paragraphs()[0];
        // Place a section break directly on the sole paragraph so section 1 (trailing) has 0 paragraphs.
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetSectionMark {
                    paragraph_id: p0,
                    break_type: Some(SectionBreakType::NextPage),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        exec(
            &mut session,
            "insert.headerFooter",
            json!({
                "action": "setDistances",
                "sectionIndex": 1,
                "headerDistanceTwips": 480,
                "footerDistanceTwips": 960
            }),
        )
        .unwrap();

        let s0 = exec(
            &mut session,
            "headerFooter.state",
            json!({ "sectionIndex": 0 }),
        )
        .unwrap();
        let s1 = exec(
            &mut session,
            "headerFooter.state",
            json!({ "sectionIndex": 1 }),
        )
        .unwrap();
        assert_eq!(s0.data["headerDistanceTwips"], 720);
        assert_eq!(s0.data["footerDistanceTwips"], 720);
        assert_eq!(s1.data["headerDistanceTwips"], 480);
        assert_eq!(s1.data["footerDistanceTwips"], 960);
    }

    #[test]
    fn table_formula_layout_and_command_refresh_round_trip() {
        use crate::slots::{ContextKind, RIBBON_TABS, slot_descriptor, slot_state};
        use rocx_store::{TransactionOptions, TreeDocOp, validate_package_invariants};

        let mut session = blank_session();
        let tbl = exec(
            &mut session,
            "table.insert",
            json!({ "rows": 3, "cols": 2, "columnWidthsTwips": [2400, 2400] }),
        )
        .expect("insert table");
        let table_id = rocx_contracts::NodeId(tbl.data["tableId"].as_u64().unwrap());
        let cell_ids: Vec<rocx_contracts::NodeId> = tbl.data["cellIds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| rocx_contracts::NodeId(v.as_u64().unwrap()))
            .collect();
        let part_id = session.package().main_part_id().clone();

        let p00 = super::first_paragraph_inside(
            rocx_store::ops::find_element_in_part(session.package().main_part(), cell_ids[0])
                .unwrap(),
        )
        .unwrap();
        let p10 = super::first_paragraph_inside(
            rocx_store::ops::find_element_in_part(session.package().main_part(), cell_ids[2])
                .unwrap(),
        )
        .unwrap();
        let p20 = super::first_paragraph_inside(
            rocx_store::ops::find_element_in_part(session.package().main_part(), cell_ids[4])
                .unwrap(),
        )
        .unwrap();

        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: p00,
                        offset: 0,
                        text: "10".to_owned(),
                    },
                    TreeDocOp::InsertText {
                        paragraph_id: p10,
                        offset: 0,
                        text: "25".to_owned(),
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();

        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p20,
                    utf16_offset: 0,
                },
            ))
            .unwrap();

        assert!(slot_descriptor("table.formula").is_some());
        assert!(slot_state(&session, "table.formula").enabled);
        let table_tab = RIBBON_TABS
            .iter()
            .find(|t| t.context == Some(ContextKind::Table))
            .expect("contextual Table tab");
        assert!(
            table_tab
                .groups
                .iter()
                .any(|g| g.id == "table.data" && g.slots.contains(&"table.formula"))
        );

        let res = exec(
            &mut session,
            "table.formula",
            json!({ "formula": "=SUM(ABOVE)", "numberFormat": "$#,##0.00" }),
        )
        .expect("table.formula executes");
        assert_eq!(res.data["result"], "$35.00");

        // Update cell (1,0) and verify table.refreshFormulas updates the cached result.
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p10,
                    offset: 2,
                    text: "0".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let refreshed = exec(
            &mut session,
            "table.refreshFormulas",
            json!({ "tableId": table_id.0 }),
        )
        .expect("table.refreshFormulas executes");
        assert_eq!(refreshed.data["tableId"], table_id.0);
        let updated_p20 =
            rocx_store::ops::find_element_in_part(session.package().main_part(), p20).unwrap();
        assert_eq!(
            rocx_store::project_final_paragraph_text(updated_p20),
            "$260.00"
        );

        // Layout reflects evaluated value immediately even before refresh if edited again.
        let root_p = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: p00,
                        offset: 2,
                        text: "0".to_owned(),
                    },
                    TreeDocOp::InsertText {
                        paragraph_id: root_p,
                        offset: 0,
                        text: "$350.00".to_owned(),
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let doc = session.ensure_layout().expect("layout snapshot");
        let tbl_box = doc
            .pages
            .iter()
            .flat_map(|p| p.columns.iter())
            .flat_map(|c| c.blocks.iter())
            .find_map(|b| match b {
                rocx_layout::BlockBox::Table(t) => Some(t),
                _ => None,
            })
            .expect("laid-out table");
        let ref_glyphs: Vec<u32> = doc.pages[0].columns[0]
            .blocks
            .iter()
            .filter_map(|b| match b {
                rocx_layout::BlockBox::Paragraph(p) if p.paragraph_id == root_p => Some(p),
                _ => None,
            })
            .flat_map(|p| p.lines.iter())
            .flat_map(|l| l.runs.iter())
            .flat_map(|r| r.glyphs.iter().map(|g| g.glyph_id))
            .collect();
        let laid_out_cell_glyphs: Vec<u32> = tbl_box.rows[2].cells[0]
            .blocks
            .iter()
            .filter_map(|b| match b {
                rocx_layout::BlockBox::Paragraph(p) => Some(p),
                _ => None,
            })
            .flat_map(|p| p.lines.iter())
            .flat_map(|l| l.runs.iter())
            .flat_map(|r| r.glyphs.iter().map(|g| g.glyph_id))
            .collect();
        assert!(!ref_glyphs.is_empty());
        assert_eq!(laid_out_cell_glyphs, ref_glyphs);

        validate_package_invariants(session.package()).expect("valid package invariants");
        assert!(session.undo().is_some());
        assert!(session.redo().is_some());
    }

    #[test]
    fn table_sort_and_convert_commands_update_selection_and_respect_readonly() {
        use rocx_contracts::NodeId;
        use rocx_store::{NodeKind, OoxmlNode, TransactionOptions, TreeDocOp};

        use crate::{ContextKind, RIBBON_TABS, slot_descriptor, slot_state};

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let part_id = session.package().main_part_id().clone();
        let p0 = session.store().body().index().paragraphs()[0];
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 0,
                        text: "Item,Score".to_owned(),
                    },
                    TreeDocOp::SplitParagraph {
                        paragraph_id: p0,
                        offset: "Item,Score".len(),
                        tail_style_id: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let p1 = session.store().body().index().paragraphs()[1];
        session
            .transact_story(
                StoryScope::Body,
                [
                    TreeDocOp::InsertText {
                        paragraph_id: p1,
                        offset: 0,
                        text: "Zebra,10".to_owned(),
                    },
                    TreeDocOp::SplitParagraph {
                        paragraph_id: p1,
                        offset: "Zebra,10".len(),
                        tail_style_id: None,
                    },
                ],
                TransactionOptions::interactive(),
            )
            .unwrap();
        let p2 = session.store().body().index().paragraphs()[2];
        session
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p2,
                    offset: 0,
                    text: "Apple,20".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p2,
                        utf16_offset: 8,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        // Slot and Ribbon group wiring checks.
        assert!(slot_descriptor("table.convertTextToTable").is_some());
        assert!(slot_descriptor("table.sort").is_some());
        assert!(slot_descriptor("table.convertTableToText").is_some());
        let insert_tab = RIBBON_TABS.iter().find(|t| t.id == "insert").unwrap();
        assert!(
            insert_tab
                .groups
                .iter()
                .any(|g| g.id == "insert.tables" && g.slots.contains(&"table.convertTextToTable"))
        );
        let table_tab = RIBBON_TABS
            .iter()
            .find(|t| t.context == Some(ContextKind::Table))
            .unwrap();
        assert!(table_tab.groups.iter().any(|g| {
            g.id == "table.data"
                && g.slots.contains(&"table.sort")
                && g.slots.contains(&"table.convertTableToText")
        }));

        assert!(slot_state(&session, "table.convertTextToTable").enabled);
        assert!(!slot_state(&session, "table.sort").enabled);

        let conv_res = exec(
            &mut session,
            "table.convertTextToTable",
            json!({ "separator": "comma" }),
        )
        .expect("table.convertTextToTable executes");
        let tbl_id = NodeId(conv_res.data["tableId"].as_u64().unwrap());
        assert_eq!(session.store().body().index().tables().len(), 1);
        // Selection moved inside newly created table's first cell.
        let sel_para = session.ordered_selection().start.paragraph_id;
        assert!(
            rocx_store::ops::find_element_in_part(session.package().main_part(), sel_para)
                .is_some()
        );
        assert!(slot_state(&session, "table.sort").enabled);
        assert!(slot_state(&session, "table.convertTableToText").enabled);

        exec(
            &mut session,
            "table.sort",
            json!({
                "tableId": tbl_id.0,
                "hasHeaderRow": true,
                "caseSensitive": false,
                "keys": [{ "columnIndex": 0, "sortType": "text", "direction": "asc" }]
            }),
        )
        .expect("table.sort executes");

        let tbl =
            rocx_store::ops::find_element_in_part(session.package().main_part(), tbl_id).unwrap();
        let row1_cell0 = tbl
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableRow)
            .nth(1)
            .and_then(|tr| {
                tr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .find(|e| e.kind == NodeKind::TableCell)
            })
            .and_then(|tc| super::first_paragraph_inside(tc))
            .unwrap();
        assert_eq!(
            rocx_store::project_final_paragraph_text(
                rocx_store::ops::find_element_in_part(session.package().main_part(), row1_cell0)
                    .unwrap()
            ),
            "Apple"
        );

        let to_text_res = exec(
            &mut session,
            "table.convertTableToText",
            json!({ "tableId": tbl_id.0, "separator": "tab" }),
        )
        .expect("table.convertTableToText executes");
        assert!(session.store().body().index().tables().is_empty());
        let first_new_p = NodeId(to_text_res.data["paragraphIds"][0].as_u64().unwrap());
        assert_eq!(session.ordered_selection().start.paragraph_id, first_new_p);

        // Read-only protection disables slots and rejects command execution.
        exec(
            &mut session,
            "review.setDocumentProtection",
            json!({ "edit": "readOnly", "enforced": true }),
        )
        .unwrap();
        assert!(!slot_state(&session, "table.convertTextToTable").enabled);
        assert!(!slot_state(&session, "table.sort").enabled);
        let err = exec(
            &mut session,
            "table.convertTextToTable",
            json!({ "separator": "tab" }),
        )
        .expect_err("readOnly rejects table.convertTextToTable");
        assert!(matches!(
            err,
            CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
        ));
    }

    fn new_normal_session() -> EditorSession {
        let tpl = rocx_store::embedded_default_normal_dotx();
        let pkg = rocx_store::new_document_from_template(&tpl, None, true).unwrap();
        EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
    }

    #[test]
    fn caption_tof_cross_ref_and_update_all_commands_round_trip() {
        use crate::slots::slot_state;

        let mut session = new_normal_session();
        let p0 = session.store().body().index().paragraphs()[0];
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "System Overview" }),
        )
        .unwrap();
        exec(
            &mut session,
            "style.apply",
            json!({ "styleId": "Heading1" }),
        )
        .unwrap();

        let cap_res = exec(
            &mut session,
            "insert.caption",
            json!({
                "anchorParagraphId": p0.0,
                "label": "Figure",
                "text": "Architecture",
                "separator": ": ",
                "position": "below"
            }),
        )
        .expect("insert.caption");
        let cap_id = rocx_contracts::NodeId(cap_res.data["captionParagraphId"].as_u64().unwrap());

        let tof_res = exec(
            &mut session,
            "insert.tableOfFigures",
            json!({
                "insertAfterParagraphId": p0.0,
                "label": "Figure",
                "includeLabelAndNumber": true,
                "hyperlink": true
            }),
        )
        .expect("insert.tableOfFigures");
        assert!(tof_res.data["tofId"].as_u64().is_some());

        let targets = exec(
            &mut session,
            "doc.crossReferenceTargets",
            json!({ "targetKind": "caption" }),
        )
        .expect("doc.crossReferenceTargets");
        let list = targets.data["targets"].as_array().expect("targets array");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0]["paragraphId"], cap_id.0);

        exec(
            &mut session,
            "insert.crossReference",
            json!({
                "targetKind": "caption",
                "paragraphId": cap_id.0,
                "insertAs": "labelAndNumber",
                "hyperlink": true
            }),
        )
        .expect("insert.crossReference");

        let upd = exec(&mut session, "fields.updateAll", json!({})).expect("fields.updateAll");
        assert!(upd.data.get("updatedCount").is_some());
        assert!(slot_state(&session, "insert.caption").enabled);
        assert!(slot_state(&session, "insert.tableOfFigures").enabled);
        assert!(slot_state(&session, "insert.crossReference").enabled);
        assert!(slot_state(&session, "fields.updateAll").enabled);

        // ReadOnly protection rejects mutations while allowing doc.crossReferenceTargets.
        exec(
            &mut session,
            "review.setDocumentProtection",
            json!({ "edit": "readOnly", "enforced": true }),
        )
        .unwrap();
        assert!(
            exec(&mut session, "doc.crossReferenceTargets", json!({})).is_ok(),
            "readOnly must still allow doc.crossReferenceTargets"
        );
        for cmd_name in [
            "insert.caption",
            "insert.tableOfFigures",
            "insert.crossReference",
            "fields.updateAll",
        ] {
            let err =
                exec(&mut session, cmd_name, json!({})).expect_err("readOnly must reject mutation");
            assert!(matches!(
                err,
                CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
            ));
        }
    }

    #[test]
    fn cross_reference_all_kinds_update_all_undo_redo_and_rejections() {
        let mut s = new_normal_session();
        let p0 = s.store().body().index().paragraphs()[0];
        exec(&mut s, "edit.insertText", json!({ "text": "Heading One" })).unwrap();
        exec(&mut s, "style.apply", json!({ "styleId": "Heading1" })).unwrap();

        exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
        let p1 = s.store().body().index().paragraphs()[1];
        exec(&mut s, "edit.insertText", json!({ "text": "List Step" })).unwrap();
        exec(&mut s, "paragraph.listToggle", json!({ "kind": "ordered" })).unwrap();

        exec(&mut s, "insert.footnote", json!({ "text": "Ref note" })).unwrap();
        let fn_targets = exec(
            &mut s,
            "doc.crossReferenceTargets",
            json!({ "targetKind": "footnote" }),
        )
        .unwrap();
        let fn_id = fn_targets.data["targets"][0]["noteId"].as_i64().unwrap();
        exec(
            &mut s,
            "insert.bookmark",
            json!({ "paragraphId": p0.0, "start": 0, "end": 7, "name": "UserBm" }),
        )
        .unwrap();

        let cap = exec(
            &mut s,
            "insert.caption",
            json!({
                "anchorParagraphId": p1.0,
                "label": "Table",
                "text": "Metrics",
                "position": "below",
                "includeChapterNumber": true
            }),
        )
        .unwrap();
        let cap_id = cap.data["captionParagraphId"].as_u64().unwrap();

        exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
        let refs_pid = s
            .store()
            .body()
            .index()
            .paragraphs()
            .last()
            .copied()
            .unwrap();
        s.set_selection(DocumentSelection::collapsed(
            StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: s.package().main_part_id().clone(),
                paragraph_id: refs_pid,
                utf16_offset: 0,
            },
        ))
        .unwrap();

        // Test caption labelAndNumber -> produces "Table 1" (not ": Metrics") and creates deterministic _RefLbl bookmark.
        let r_cap_lbl = exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "caption", "paragraphId": cap_id, "insertAs": "labelAndNumber", "hyperlink": true }),
        )
        .unwrap();
        assert_eq!(r_cap_lbl.data["bookmarkCreated"], true);
        assert!(
            r_cap_lbl.data["instruction"]
                .as_str()
                .unwrap()
                .contains("REF _RefLbl")
        );

        // Heading full paragraph gets deterministic `_Ref...` (reused on subsequent refs), Bookmark uses `UserBm`.
        let r_hdg = exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "heading", "paragraphId": p0.0, "insertAs": "pageNumber", "hyperlink": false }),
        )
        .unwrap();
        assert_eq!(r_hdg.data["bookmarkCreated"], true);
        let hdg_bm = r_hdg.data["bookmark"].as_str().unwrap().to_owned();
        assert_eq!(r_hdg.data["instruction"], format!("PAGEREF {hdg_bm}"));
        let r_pos = exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "heading", "paragraphId": p0.0, "insertAs": "aboveBelow" }),
        )
        .unwrap();
        assert_eq!(r_pos.data["bookmarkCreated"], false);
        assert_eq!(r_pos.data["bookmark"], hdg_bm);
        assert_eq!(r_pos.data["placeholder"], "above");

        let r_bm = exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "bookmark", "bookmark": "UserBm", "insertAs": "text" }),
        )
        .unwrap();
        assert_eq!(r_bm.data["placeholder"], "Heading");

        exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "numberedItem", "paragraphId": p1.0, "insertAs": "text" }),
        )
        .unwrap();
        let r_fn = exec(
            &mut s,
            "insert.crossReference",
            json!({ "targetKind": "footnote", "noteId": fn_id, "insertAs": "noteNumber" }),
        )
        .unwrap();
        assert!(
            r_fn.data["instruction"]
                .as_str()
                .unwrap()
                .starts_with("NOTEREF _RefNote")
        );

        // Insert another caption above p0 BEFORE TOF so updateAll has stale TOC/TOF/SEQ/REF/Formula work to refresh.
        exec(
            &mut s,
            "insert.tableOfFigures",
            json!({ "label": "Table", "includeLabelAndNumber": false }),
        )
        .unwrap();
        exec(
            &mut s,
            "insert.caption",
            json!({ "anchorParagraphId": p0.0, "label": "Table", "text": "Early", "position": "above" }),
        )
        .unwrap();
        // Add a header with a PAGE field so updateAll updates Body + Header atomically under HistoryGroup.
        exec(
            &mut s,
            "insert.headerFooter",
            json!({ "action": "create", "kind": "header", "type": "default" }),
        )
        .unwrap();
        exec(
            &mut s,
            "insert.pageField",
            json!({ "kind": "page", "placeholder": "99" }),
        )
        .unwrap();

        // Update all fields in one undo step, then verify undo & redo restore pre/post update state cleanly.
        let before_pkg = s.package().clone();
        let upd = exec(&mut s, "fields.updateAll", json!({})).expect("updateAll");
        assert!(upd.changed);
        assert!(upd.data["updatedCount"].as_u64().unwrap() >= 2);
        let after_pkg = s.package().clone();
        assert_ne!(&before_pkg, &after_pkg);
        s.undo().expect("undo updateAll in 1 step");
        assert_eq!(s.package(), &before_pkg);
        s.redo().expect("redo updateAll in 1 step");
        assert_eq!(s.package(), &after_pkg);

        // Input validation rejections.
        assert!(exec(&mut s, "insert.caption", json!({ "position": "left" })).is_err());
        assert!(
            exec(
                &mut s,
                "insert.caption",
                json!({ "includeChapterLevel": 10 })
            )
            .is_err()
        );
        assert!(exec(&mut s, "insert.caption", json!({ "unknown": 1 })).is_err());
        assert!(exec(&mut s, "insert.tableOfFigures", json!({ "unknown": 1 })).is_err());
        assert!(
            exec(
                &mut s,
                "insert.crossReference",
                json!({ "targetKind": "bad" })
            )
            .is_err()
        );
        assert!(
            exec(
                &mut s,
                "insert.crossReference",
                json!({ "insertAs": "bad" })
            )
            .is_err()
        );
        assert!(
            exec(
                &mut s,
                "insert.crossReference",
                json!({ "targetKind": "bookmark" })
            )
            .is_err()
        );
        assert!(exec(&mut s, "fields.updateAll", json!({ "extra": true })).is_err());
    }

    fn extract_sdt_content_paragraph_texts(
        part: &rocx_store::OoxmlPart,
        sdt_id: rocx_contracts::NodeId,
    ) -> Vec<String> {
        let sdt = rocx_store::ops::find_element_in_part(part, sdt_id).expect("sdt element");
        let content = sdt
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find(|e| {
                e.kind == rocx_store::NodeKind::ContentControlContent || e.is_wml("sdtContent")
            })
            .expect("sdtContent");
        content
            .children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .filter(|e| e.kind == rocx_store::NodeKind::Paragraph)
            .map(|e| rocx_store::project_final_paragraph_text(e))
            .collect()
    }

    fn extract_layout_tof_title_glyph_counts(layout: &rocx_layout::DocumentLayout) -> Vec<usize> {
        let mut out = Vec::new();
        for page in layout.pages.iter() {
            for col in page.columns.iter() {
                for item in col.blocks.iter() {
                    if let rocx_layout::BlockBox::Paragraph(p) = item
                        && p.lines.first().is_some_and(|l| {
                            !l.runs.is_empty()
                                && l.runs
                                    .iter()
                                    .all(|r| r.kind == rocx_layout::PositionedRunKind::FieldResult)
                                && l.spacers.iter().any(|s| {
                                    matches!(s.kind, rocx_layout::model::InlineSpacerKind::Tab)
                                })
                        })
                    {
                        let title_glyphs = p
                            .lines
                            .first()
                            .and_then(|l| l.runs.first())
                            .map_or(0, |r| r.glyphs.len());
                        out.push(title_glyphs);
                    }
                }
            }
        }
        out
    }

    #[test]
    fn tof_omit_label_and_number_strips_prefixes_matching_layout_synthesis() {
        use rocx_contracts::NodeId;
        use rocx_store::{TransactionOptions, TreeDocOp};

        // Case 1: Space separator ("Figure 1 Architecture") + case-insensitive label ("figure")
        {
            let mut session = new_normal_session();
            let p0 = session.store().body().index().paragraphs()[0];
            exec(&mut session, "edit.insertText", json!({ "text": "Intro" })).unwrap();
            exec(
                &mut session,
                "insert.caption",
                json!({
                    "anchorParagraphId": p0.0,
                    "label": "Figure",
                    "text": "Architecture",
                    "separator": " ",
                    "position": "below"
                }),
            )
            .unwrap();
            let tof_res = exec(
                &mut session,
                "insert.tableOfFigures",
                json!({
                    "insertAfterParagraphId": p0.0,
                    "label": "figure",
                    "includeLabelAndNumber": false,
                    "hyperlink": false
                }),
            )
            .unwrap();
            let tof_id = NodeId(tof_res.data["tofId"].as_u64().unwrap());

            let stored_before =
                extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
            let layout = session.ensure_print_layout_arc().unwrap();
            let synth_glyph_counts = extract_layout_tof_title_glyph_counts(&layout);
            assert_eq!(synth_glyph_counts, vec!["Architecture".len()]);
            assert_eq!(stored_before, vec!["Architecture\t1".to_owned()]);

            exec(&mut session, "fields.updateAll", json!({})).unwrap();
            let stored_after =
                extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
            assert_eq!(stored_after, vec!["Architecture\t1".to_owned()]);
        }

        // Case 2: Dash separator with internal colon ("Figure 1 - A: B") must yield "A: B", not "B"
        {
            let mut session = new_normal_session();
            let p0 = session.store().body().index().paragraphs()[0];
            exec(&mut session, "edit.insertText", json!({ "text": "Intro" })).unwrap();
            exec(
                &mut session,
                "insert.caption",
                json!({
                    "anchorParagraphId": p0.0,
                    "label": "Figure",
                    "text": "A: B",
                    "separator": " - ",
                    "position": "below"
                }),
            )
            .unwrap();
            let tof_res = exec(
                &mut session,
                "insert.tableOfFigures",
                json!({
                    "insertAfterParagraphId": p0.0,
                    "label": "Figure",
                    "includeLabelAndNumber": false,
                    "hyperlink": false
                }),
            )
            .unwrap();
            let tof_id = NodeId(tof_res.data["tofId"].as_u64().unwrap());

            let stored_before =
                extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
            let layout = session.ensure_print_layout_arc().unwrap();
            let synth_glyph_counts = extract_layout_tof_title_glyph_counts(&layout);
            assert_eq!(synth_glyph_counts, vec!["A: B".len()]);
            assert_eq!(stored_before, vec!["A: B\t1".to_owned()]);

            exec(&mut session, "fields.updateAll", json!({})).unwrap();
            let stored_after =
                extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
            assert_eq!(stored_after, vec!["A: B\t1".to_owned()]);
        }

        // Case 3: Caption paragraph text has lowercase label ("figure 1 - Topic") while SEQ label is "Figure"
        {
            let mut session = new_normal_session();
            let p0 = session.store().body().index().paragraphs()[0];
            exec(&mut session, "edit.insertText", json!({ "text": "Intro" })).unwrap();
            let cap_res = exec(
                &mut session,
                "insert.caption",
                json!({
                    "anchorParagraphId": p0.0,
                    "label": "Figure",
                    "text": "Topic",
                    "separator": " - ",
                    "position": "below"
                }),
            )
            .unwrap();
            let cap_id = NodeId(cap_res.data["captionParagraphId"].as_u64().unwrap());
            // Replace leading "Figure" with lowercase "figure" in caption paragraph.
            session
                .transact_story(
                    StoryScope::Body,
                    [
                        TreeDocOp::DeleteText {
                            paragraph_id: cap_id,
                            start: 0,
                            end: 6,
                        },
                        TreeDocOp::InsertText {
                            paragraph_id: cap_id,
                            offset: 0,
                            text: "figure".to_owned(),
                        },
                    ],
                    TransactionOptions::interactive(),
                )
                .unwrap();

            let tof_res = exec(
                &mut session,
                "insert.tableOfFigures",
                json!({
                    "insertAfterParagraphId": p0.0,
                    "label": "Figure",
                    "includeLabelAndNumber": false,
                    "hyperlink": false
                }),
            )
            .unwrap();
            let tof_id = NodeId(tof_res.data["tofId"].as_u64().unwrap());

            let stored_before =
                extract_sdt_content_paragraph_texts(session.package().main_part(), tof_id);
            let layout = session.ensure_print_layout_arc().unwrap();
            let synth_glyph_counts = extract_layout_tof_title_glyph_counts(&layout);
            assert_eq!(synth_glyph_counts, vec!["Topic".len()]);
            assert_eq!(stored_before, vec!["Topic\t1".to_owned()]);
        }
    }

    #[test]
    fn concordance_auto_mark_respects_sandbox_caps_and_marks_atomically() {
        use crate::sandbox::PathSandbox;
        use rocx_contracts::EngineError;
        use std::sync::atomic::{AtomicU64, Ordering};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "rocx_conc_red_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let allowed_dir = root.join("allowed");
        let outside_dir = root.join("outside");
        std::fs::create_dir_all(&allowed_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let conc_path = allowed_dir.join("terms.tsv");
        std::fs::write(&conc_path, "# comment\n\nRust\tProgramming:Rust\n").unwrap();
        let outside_path = outside_dir.join("evil.tsv");
        std::fs::write(&outside_path, "Rust\tEvil\n").unwrap();

        let cfg = SessionConfig {
            sandbox: PathSandbox::confined(vec![allowed_dir.clone()], vec![]),
            ..SessionConfig::default()
        };
        let mut session =
            EditorSession::from_package(OoxmlPackage::new_blank(), None, cfg).expect("session");
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Rust and Rustacean and Rust." }),
        )
        .unwrap();

        assert!(matches!(
            exec(
                &mut session,
                "index.applyConcordance",
                json!({ "path": outside_path.to_string_lossy() })
            ),
            Err(CommandError::SandboxViolation(_))
        ));

        let res = exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": conc_path.to_string_lossy() }),
        )
        .expect("concordance applied");
        assert_eq!(res.data["markedCount"], json!(2));

        let big_path = allowed_dir.join("huge.tsv");
        std::fs::write(&big_path, vec![b'a'; 1_048_577]).unwrap();
        assert!(matches!(
            exec(
                &mut session,
                "index.applyConcordance",
                json!({ "path": big_path.to_string_lossy() })
            ),
            Err(CommandError::Engine(EngineError::ResourceLimitExceeded(_)))
        ));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn concordance_auto_mark_rejects_unc_traversal_symlinks_caps_protected_and_skips_fields() {
        use crate::sandbox::PathSandbox;
        use rocx_contracts::EngineError;
        use std::sync::atomic::{AtomicU64, Ordering};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "rocx_conc_edge_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let allowed_dir = root.join("allowed");
        let outside_dir = root.join("outside");
        std::fs::create_dir_all(&allowed_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let outside_file = outside_dir.join("secret.tsv");
        std::fs::write(&outside_file, "Rust\tSecret\n").unwrap();

        let make_session = |pkg: OoxmlPackage| {
            let cfg = SessionConfig {
                sandbox: PathSandbox::confined(vec![allowed_dir.clone()], vec![]),
                ..SessionConfig::default()
            };
            EditorSession::from_package(pkg, None, cfg).expect("session")
        };

        let mut session = make_session(OoxmlPackage::new_blank());

        // UNC path rejected.
        assert!(matches!(
            exec(
                &mut session,
                "index.applyConcordance",
                json!({ "path": r"\\server\share\terms.tsv" })
            ),
            Err(CommandError::SandboxViolation(_))
        ));

        // Parent traversal `..` escaping sandbox rejected.
        let trav = allowed_dir.join("..").join("outside").join("secret.tsv");
        assert!(matches!(
            exec(
                &mut session,
                "index.applyConcordance",
                json!({ "path": trav.to_string_lossy() })
            ),
            Err(CommandError::SandboxViolation(_))
        ));

        // Symlink escaping sandbox AND in-sandbox leaf symlink rejected when OS supports symlinks.
        let good_conc = allowed_dir.join("terms.tsv");
        std::fs::write(&good_conc, "Alpha\tMainAlpha\nBeta\tMainBeta:SubBeta\n").unwrap();
        let escape_link = allowed_dir.join("escape_link.tsv");
        let leaf_link = allowed_dir.join("leaf_link.tsv");
        #[cfg(unix)]
        let linked_escape = std::os::unix::fs::symlink(&outside_file, &escape_link).is_ok();
        #[cfg(windows)]
        let linked_escape = std::os::windows::fs::symlink_file(&outside_file, &escape_link).is_ok();
        if linked_escape {
            assert!(matches!(
                exec(
                    &mut session,
                    "index.applyConcordance",
                    json!({ "path": escape_link.to_string_lossy() })
                ),
                Err(CommandError::SandboxViolation(_))
            ));
        }
        #[cfg(unix)]
        let linked_leaf = std::os::unix::fs::symlink(&good_conc, &leaf_link).is_ok();
        #[cfg(windows)]
        let linked_leaf = std::os::windows::fs::symlink_file(&good_conc, &leaf_link).is_ok();
        if linked_leaf {
            assert!(matches!(
                exec(
                    &mut session,
                    "index.applyConcordance",
                    json!({ "path": leaf_link.to_string_lossy() })
                ),
                Err(CommandError::SandboxViolation(_))
            ));
        }

        // Exact 2_000 rule cap succeeds, while 2_001 fails with ResourceLimitExceeded.
        let mut ok_2000 = String::new();
        for i in 0..2_000 {
            ok_2000.push_str(&format!("Term{i}\tEntry{i}\n"));
        }
        let max_ok_path = allowed_dir.join("rules2000.tsv");
        std::fs::write(&max_ok_path, ok_2000.as_bytes()).unwrap();
        let over_path = allowed_dir.join("rules2001.tsv");
        let mut bad_2001 = ok_2000;
        bad_2001.push_str("Term2000\tEntry2000\n");
        std::fs::write(&over_path, bad_2001.as_bytes()).unwrap();
        assert!(
            exec(
                &mut session,
                "index.applyConcordance",
                json!({ "path": max_ok_path.to_string_lossy() })
            )
            .is_ok()
        );
        assert!(matches!(
            exec(
                &mut session,
                "index.applyConcordance",
                json!({ "path": over_path.to_string_lossy() })
            ),
            Err(CommandError::Engine(EngineError::ResourceLimitExceeded(_)))
        ));

        // Body skipping: XE, TOC, INDEX, REF field, hyperlink, locked SDT, delText, vanish, and duplicate offset XE.
        let xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <w:body>
                    <w:p>
                        <w:r><w:t>Alpha</w:t></w:r>
                        <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                        <w:r><w:instrText xml:space="preserve"> XE "MainAlpha" </w:instrText></w:r>
                        <w:r><w:fldChar w:fldCharType="end"/></w:r>
                        <w:r><w:t xml:space="preserve"> and Beta plus </w:t></w:r>
                        <w:hyperlink w:anchor="bm"><w:r><w:t>Alpha</w:t></w:r></w:hyperlink>
                        <w:r><w:rPr><w:vanish/></w:rPr><w:t>Alpha</w:t></w:r>
                        <w:del w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:delText>Alpha</w:delText></w:r></w:del>
                    </w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="2"/><w:lock w:val="contentLocked"/></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:t>Alpha</w:t></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="3"/><w:docPartObj><w:docPartGallery w:val="Index"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> INDEX \c "2" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Alpha 1</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
        );
        let pkg_from_xml = |doc_xml: &str| {
            let styles_xml = format!(
                r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
            );
            let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
            let ct = format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
            );
            let root_rels = format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
            );
            let doc_rels = format!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
            );
            let zip = write_zip_deterministic(&[
                ("[Content_Types].xml".to_owned(), ct.as_bytes()),
                ("_rels/.rels".to_owned(), root_rels.as_bytes()),
                (
                    "word/_rels/document.xml.rels".to_owned(),
                    doc_rels.as_bytes(),
                ),
                ("word/document.xml".to_owned(), doc_xml.as_bytes()),
                ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
                ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ])
            .unwrap();
            OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
                .unwrap()
                .0
        };
        let pkg = pkg_from_xml(&xml);
        let mut skip_session = make_session(pkg);
        let pre_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(skip_session.package().main_part()).unwrap(),
        )
        .unwrap();

        // Only "Beta" in editable paragraph 0 should be marked (Alpha already has MainAlpha at offset 5, and other Alphas are hyperlink/vanish/del/locked/INDEX).
        let conc_res = exec(
            &mut skip_session,
            "index.applyConcordance",
            json!({ "path": good_conc.to_string_lossy() }),
        )
        .expect("concordance on mixed doc");
        assert_eq!(conc_res.data["markedCount"], json!(1));

        // Atomic single-transaction undo & redo.
        skip_session.undo().unwrap();
        let after_undo_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(skip_session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert_eq!(after_undo_xml, pre_xml);
        skip_session.redo().unwrap();
        let post_redo_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(skip_session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(post_redo_xml.contains("MainBeta:SubBeta"));

        // markAll single-transaction undo & redo (trailing space separates from "Alpha").
        exec(
            &mut skip_session,
            "edit.insertText",
            json!({ "text": "Gamma Gamma " }),
        )
        .unwrap();
        let ma = exec(
            &mut skip_session,
            "insert.markIndexEntry",
            json!({ "mainEntry": "Gamma", "markAll": true }),
        )
        .expect("markAll");
        assert_eq!(ma.data["markedCount"], json!(2));
        skip_session.undo().unwrap();

        // ReadOnly document protection blocks all Index/TC/XE/Concordance mutations before disk read.
        exec(
            &mut skip_session,
            "review.setDocumentProtection",
            json!({ "edit": "readOnly", "enforced": true }),
        )
        .unwrap();
        for (cmd, params) in [
            (
                "index.applyConcordance",
                json!({ "path": good_conc.to_string_lossy() }),
            ),
            ("insert.markIndexEntry", json!({ "mainEntry": "Blocked" })),
            (
                "insert.markTcEntry",
                json!({ "text": "Blocked", "level": 1 }),
            ),
            ("insert.index", json!({ "columns": 2 })),
        ] {
            let err = exec(&mut skip_session, cmd, params)
                .expect_err("ReadOnly must reject Index/TC/XE commands");
            assert!(
                matches!(
                    err,
                    CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
                ),
                "unexpected error for {cmd}: {err:?}"
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn tc_xe_and_fields_update_all_rebuilds_index_and_settles_two_passes() {
        use rocx_contracts::NodeId;
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Index Page</w:t></w:r></w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="99"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o "1-3" \f C </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Old TOC</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:bookmarkStart w:id="1" w:name="SpanBm"/><w:r><w:t>Range Start</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t>Compiler One</w:t></w:r><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t>Range End and Compiler Two</w:t></w:r><w:bookmarkEnd w:id="1"/><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t>Compiler Three and Late TC</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let paras = session.store().body().index().paragraphs().to_vec();
        let p0 = paras[0];
        let p_page2 = paras[3];
        let p_page3 = paras[4];
        let p_page4 = paras[5];
        let p_page5 = paras[6];

        let toc_id = session
            .package()
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sdt"))
            .unwrap()
            .id;

        // Insert INDEX SDT after p0 (before the TOC and page-1 break paragraph).
        let idx_res = exec(
            &mut session,
            "insert.index",
            json!({
                "insertAfterParagraphId": p0.0,
                "columns": 2,
                "headingLetter": true,
                "runIn": false
            }),
        )
        .expect("insert index");
        let index_id = NodeId(idx_res.data["indexId"].as_u64().unwrap());

        let p4_len = "Range End and Compiler Two".encode_utf16().count();
        for (pid, text_off) in [
            (p_page3, "Compiler One".len()),
            (p_page4, p4_len),
            (p_page5, "Compiler Three".len()),
        ] {
            exec(
                &mut session,
                "insert.markIndexEntry",
                json!({
                    "paragraphId": pid.0,
                    "offset": text_off,
                    "mainEntry": "Compiler",
                    "subEntry": "Frontend"
                }),
            )
            .unwrap();
        }
        exec(
            &mut session,
            "insert.markIndexEntry",
            json!({
                "paragraphId": p_page2.0,
                "offset": 0,
                "mainEntry": "SpanEntry",
                "rangeBookmark": "SpanBm",
                "bold": true
            }),
        )
        .unwrap();
        exec(
            &mut session,
            "insert.markIndexEntry",
            json!({
                "paragraphId": p_page5.0,
                "offset": 0,
                "mainEntry": "Parser",
                "crossRef": "See Compiler"
            }),
        )
        .unwrap();
        exec(
            &mut session,
            "insert.markTcEntry",
            json!({
                "paragraphId": p_page5.0,
                "offset": 0,
                "text": "Late Chapter",
                "level": 1,
                "identifier": "C"
            }),
        )
        .unwrap();

        exec(&mut session, "fields.updateAll", json!({}))
            .expect("updateAll rebuilds TOC and INDEX");

        let index_texts =
            extract_sdt_content_paragraph_texts(session.package().main_part(), index_id);
        assert!(
            index_texts
                .iter()
                .any(|l| l.contains("Frontend, 3\u{2013}5")),
            "expected collapsed 3–5 range in rebuilt INDEX SDT, got {index_texts:?}"
        );
        assert!(
            index_texts
                .iter()
                .any(|l| l.contains("SpanEntry, 2\u{2013}4")),
            "expected bookmark range 2–4 in rebuilt INDEX SDT, got {index_texts:?}"
        );
        assert!(
            index_texts
                .iter()
                .any(|l| l.contains("Parser, See Compiler")),
            "expected cross-reference preserved in INDEX SDT, got {index_texts:?}"
        );

        let toc_texts = extract_sdt_content_paragraph_texts(session.package().main_part(), toc_id);
        assert!(
            toc_texts.iter().any(|l| l.contains("Late Chapter\t5")),
            "expected TC entry settled on page 5 in TOC SDT, got {toc_texts:?}"
        );

        let rev_after_pass1 = session.snapshot().revision;
        let layout_pass1 = session.ensure_print_layout_arc().unwrap();
        exec(&mut session, "fields.updateAll", json!({})).unwrap();
        let index_texts_pass2 =
            extract_sdt_content_paragraph_texts(session.package().main_part(), index_id);
        let toc_texts_pass2 =
            extract_sdt_content_paragraph_texts(session.package().main_part(), toc_id);
        assert_eq!(index_texts_pass2, index_texts);
        assert_eq!(toc_texts_pass2, toc_texts);
        let layout_pass2 = session.ensure_print_layout_arc().unwrap();
        assert_eq!(layout_pass2.index_entries, layout_pass1.index_entries);
        assert_eq!(layout_pass2.bookmarks, layout_pass1.bookmarks);

        // Without TOC SDT (only INDEX SDT), second fields.updateAll pass is an exact no-op with identical layout_hash.
        let mut pure_idx_session = session;
        pure_idx_session
            .transact_story(
                StoryScope::Body,
                [rocx_store::TreeDocOp::RemoveToc { toc_id }],
                rocx_store::TransactionOptions::interactive(),
            )
            .unwrap();
        exec(&mut pure_idx_session, "fields.updateAll", json!({})).unwrap();
        let l1 = pure_idx_session.ensure_print_layout_arc().unwrap();
        let pure_second = exec(&mut pure_idx_session, "fields.updateAll", json!({})).unwrap();
        let l2 = pure_idx_session.ensure_print_layout_arc().unwrap();
        assert!(
            !pure_second.changed && rev_after_pass1 != pure_idx_session.snapshot().revision,
            "pure INDEX fields.updateAll must settle with changed == false on pass 2"
        );
        assert_eq!(l1.layout_hash(), l2.layout_hash());
    }

    #[test]
    fn mark_all_and_concordance_skip_revision_adjacent_and_rpr_change_matches_atomically() {
        use crate::sandbox::PathSandbox;
        use std::sync::atomic::{AtomicU64, Ordering};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let root = std::env::temp_dir().join(format!(
            "rocx_conc_rev_{}_{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        let conc_path = root.join("rev_terms.tsv");
        std::fs::write(&conc_path, "Cargo\tTooling:Cargo\nRust\tLang:Rust\n").unwrap();

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:t>Rust</w:t></w:r>
                        <w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:t> added</w:t></w:r></w:ins>
                        <w:r><w:t xml:space="preserve"> clean Rust </w:t></w:r>
                        <w:r><w:t>Rust</w:t></w:r>
                        <w:del w:id="2" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r><w:delText> old</w:delText></w:r></w:del>
                        <w:r><w:t xml:space="preserve"> </w:t></w:r>
                        <w:r><w:rPr><w:b/><w:rPrChange w:id="3" w:author="A" w:date="2026-01-01T00:00:00Z"><w:rPr/></w:rPrChange></w:rPr><w:t>Rust</w:t></w:r>
                        <w:r><w:t xml:space="preserve"> and Rust.</w:t></w:r>
                    </w:p>
                    <w:p><w:r><w:t>Cargo and Rust.</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let cfg = SessionConfig {
            sandbox: PathSandbox::confined(vec![root.clone()], vec![]),
            ..SessionConfig::default()
        };
        let mut session = EditorSession::from_package(pkg, None, cfg).unwrap();

        let ma = exec(
            &mut session,
            "insert.markIndexEntry",
            json!({ "mainEntry": "Rust", "markAll": true }),
        )
        .expect("markAll must skip revision-touched occurrences without aborting clean matches");
        assert_eq!(ma.data["markedCount"], json!(3));

        session.undo().unwrap();
        let conc = exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": conc_path.to_string_lossy() }),
        )
        .expect(
            "concordance must skip revision-touched occurrences without aborting clean matches",
        );
        assert_eq!(conc.data["markedCount"], json!(4));

        let layout = session.ensure_print_layout_arc().unwrap();
        assert_eq!(layout.index_entries.len(), 4);
        assert_eq!(
            layout
                .index_entries
                .iter()
                .filter(|e| e.main_entry == "Lang")
                .count(),
            3
        );
        assert_eq!(
            layout
                .index_entries
                .iter()
                .filter(|e| e.main_entry == "Tooling")
                .count(),
            1
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn mark_all_and_concordance_align_utf16_offsets_across_pict_and_object() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:v="urn:schemas-microsoft-com:vml">
                <w:body>
                    <w:p><w:r><w:pict><v:rect style="width:10pt;height:10pt"/></w:pict><w:t xml:space="preserve">Alpha </w:t></w:r><w:r><w:object/></w:r><w:r><w:t>Rust 😀 tail</w:t></w:r></w:p>
                    <w:p><w:r><w:pict><v:rect style="width:10pt;height:10pt"/></w:pict><w:t xml:space="preserve">Alpha </w:t></w:r><w:r><w:object/></w:r><w:r><w:t>Rust</w:t></w:r></w:p>
                    <w:p><w:r><w:pict><v:shape><v:textbox><w:txbxContent><w:p><w:r><w:t>Rust</w:t></w:r></w:p></w:txbxContent></v:textbox></v:shape></w:pict><w:t>AfterBox Rust</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        let ma = exec(
            &mut session,
            "insert.markIndexEntry",
            json!({ "mainEntry": "Rust", "markAll": true }),
        )
        .expect("markAll after pict/object must align UTF-16 offsets");
        assert_eq!(ma.data["markedCount"], json!(3));

        // Verify XE in paragraph 0 sits exactly between "Alpha Rust" and " 😀 tail" (not shifted).
        let xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(
            xml.contains(
                r#"<w:t>Rust</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> XE &quot;Rust&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:t xml:space="preserve"> 😀 tail</w:t>"#
            ),
            "expected XE immediately after Rust before surrogate emoji, got: {xml}"
        );
    }

    #[test]
    fn insert_index_persists_entry_type_and_separator_across_update_all_and_reload() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Index Anchor</w:t></w:r></w:p>
                    <w:p><w:r><w:t>Water</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> XE "Water:Boiling" \f "chem" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                    <w:p><w:r><w:t>Widget</w:t></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> XE "Widget" </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];

        let idx_res = exec(
            &mut session,
            "insert.index",
            json!({
                "insertAfterParagraphId": p0.0,
                "columns": 3,
                "headingLetter": true,
                "runIn": true,
                "entryType": "chem",
                "separator": "; "
            }),
        )
        .expect("insert.index");
        let index_id = rocx_contracts::NodeId(idx_res.data["indexId"].as_u64().unwrap());

        let sdt_elem =
            rocx_store::ops::find_element_in_part(session.package().main_part(), index_id)
                .expect("index sdt");
        let instr = super::extract_sdt_field_instruction_by_kw(sdt_elem, "INDEX")
            .expect("INDEX instruction");
        let parsed = rocx_layout::parse_index_spec(&instr).expect("parsed INDEX spec");
        assert_eq!(parsed.columns, 3);
        assert_eq!(parsed.heading_template.as_deref(), Some("A"));
        assert!(parsed.run_in);
        assert_eq!(parsed.entry_type.as_deref(), Some("chem"));
        assert_eq!(parsed.separator, "; ");

        exec(&mut session, "fields.updateAll", json!({})).expect("updateAll");
        let texts = extract_sdt_content_paragraph_texts(session.package().main_part(), index_id);
        assert!(
            texts.iter().any(|t| t == "Water; Boiling; 1"),
            "expected filtered chem entry with `; ` separator after updateAll, got {texts:?}"
        );
        assert!(
            !texts.iter().any(|t| t.contains("Widget")),
            "untyped Widget must stay filtered out by \\f \"chem\", got {texts:?}"
        );

        let bytes = session.package().to_bytes().unwrap();
        let reloaded_pkg = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut reloaded =
            EditorSession::from_package(reloaded_pkg, None, SessionConfig::default()).unwrap();
        exec(&mut reloaded, "fields.updateAll", json!({})).expect("updateAll after reload");
        let reloaded_sdt = reloaded
            .package()
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| super::is_index_sdt_elem(e))
            .expect("reloaded index sdt");
        let reloaded_instr = super::extract_sdt_field_instruction_by_kw(reloaded_sdt, "INDEX")
            .expect("reloaded INDEX instr");
        let reloaded_spec = rocx_layout::parse_index_spec(&reloaded_instr).expect("reloaded spec");
        assert_eq!(reloaded_spec.entry_type.as_deref(), Some("chem"));
        assert_eq!(reloaded_spec.separator, "; ");
        let reloaded_texts =
            extract_sdt_content_paragraph_texts(reloaded.package().main_part(), reloaded_sdt.id);
        assert_eq!(reloaded_texts, texts);
    }

    #[test]
    fn citations_and_bibliography_settle_ieee_numbering_and_style_switch() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        exec(
            &mut session,
            "edit.insertText",
            json!({ "paragraphId": p0.0, "offset": 0, "text": "First  and second ." }),
        )
        .unwrap();

        exec(
            &mut session,
            "bibliography.upsertSource",
            json!({
                "tag": "Zeta24",
                "sourceType": "Book",
                "title": "Rust Architecture",
                "authors": [{ "first": "Alice", "middle": "", "last": "Zeta" }],
                "year": "2024",
                "publisher": "Acme"
            }),
        )
        .expect("upsert Zeta24");
        exec(
            &mut session,
            "bibliography.upsertSource",
            json!({
                "tag": "Alpha20",
                "sourceType": "JournalArticle",
                "title": "Typography",
                "authors": [{ "first": "Bob", "middle": "", "last": "Alpha" }],
                "year": "2020",
                "journalName": "Doc Eng",
                "volume": "4",
                "pages": "1-12"
            }),
        )
        .expect("upsert Alpha20");

        exec(
            &mut session,
            "bibliography.insertCitation",
            json!({ "paragraphId": p0.0, "offset": 6, "tag": "Zeta24" }),
        )
        .expect("insert citation Zeta24");
        let len_after_first = super::project_final_paragraph_text(
            super::find_element_in_part(session.package().main_part(), p0).unwrap(),
        )
        .encode_utf16()
        .count();
        exec(
            &mut session,
            "bibliography.insertCitation",
            json!({ "paragraphId": p0.0, "offset": len_after_first - 1, "tag": "Alpha20", "pages": "7" }),
        )
        .expect("insert citation Alpha20");

        let bib_res = exec(
            &mut session,
            "bibliography.insertBibliography",
            json!({ "insertAfterParagraphId": p0.0, "title": "References" }),
        )
        .expect("insertBibliography");
        let bib_id = rocx_contracts::NodeId(bib_res.data["bibliographyId"].as_u64().unwrap());

        // Default APA: alphabetical Alpha20 before Zeta24.
        let (_, apa_fields) = session.collect_settled_field_values().expect("apa settled");
        let apa_vals: Vec<&String> = apa_fields.values().collect();
        assert!(
            apa_vals.iter().any(|v| v.as_str() == "(Zeta, 2024)"),
            "apa_vals={apa_vals:?}"
        );
        assert!(
            apa_vals.iter().any(|v| v.as_str() == "(Alpha, 2020, p. 7)"),
            "apa_vals={apa_vals:?}"
        );

        // Switch to IEEE: first-cited Zeta24 is [1], second Alpha20 is [2].
        exec(
            &mut session,
            "bibliography.setStyle",
            json!({ "style": "ieee" }),
        )
        .expect("setStyle ieee");
        exec(&mut session, "fields.updateAll", json!({})).expect("updateAll");
        let (_, ieee_fields) = session
            .collect_settled_field_values()
            .expect("ieee settled");
        let ieee_vals: Vec<&String> = ieee_fields.values().collect();
        assert!(
            ieee_vals.iter().any(|v| v.as_str() == "[1]"),
            "ieee_vals={ieee_vals:?}"
        );
        assert!(
            ieee_vals.iter().any(|v| v.as_str() == "[2, p. 7]"),
            "ieee_vals={ieee_vals:?}"
        );

        let cached_p0 = super::project_final_paragraph_text(
            super::find_element_in_part(session.package().main_part(), p0).unwrap(),
        );
        assert!(cached_p0.contains("[1]"), "cached_p0={cached_p0}");
        assert!(cached_p0.contains("[2, p. 7]"), "cached_p0={cached_p0}");

        let bib_texts = extract_sdt_content_paragraph_texts(session.package().main_part(), bib_id);
        assert!(
            bib_texts
                .iter()
                .any(|t| t.starts_with("[1]") && t.contains("Zeta"))
        );
        assert!(
            bib_texts
                .iter()
                .any(|t| t.starts_with("[2]") && t.contains("Alpha"))
        );
    }

    #[test]
    fn citations_and_bibliography_enforce_readonly_protection_validation_and_undo_redo() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let reg = crate::commands::builtin_registry();
        let list_meta = reg
            .meta("bibliography.listSources")
            .expect("listSources meta");
        assert!(!crate::control::is_non_idempotent_command(
            "bibliography.listSources",
            list_meta,
        ));

        let invalid_tag = exec(
            &mut session,
            "bibliography.upsertSource",
            json!({ "tag": "bad tag", "sourceType": "Book", "title": "Invalid" }),
        )
        .unwrap_err();
        assert!(matches!(
            invalid_tag,
            crate::error::CommandError::Rejected(rocx_store::StoreRejection::InvalidArgs(_))
        ));
        assert_eq!(invalid_tag.control_error_code(), ControlErrorCode::Rejected);

        let unsafe_url = exec(
            &mut session,
            "bibliography.upsertSource",
            json!({
                "tag": "Web01",
                "sourceType": "InternetSite",
                "title": "Unsafe",
                "url": "javascript:alert(1)"
            }),
        )
        .unwrap_err();
        assert!(matches!(
            unsafe_url,
            crate::error::CommandError::Rejected(rocx_store::StoreRejection::InvalidArgs(_))
        ));
        assert_eq!(unsafe_url.control_error_code(), ControlErrorCode::Rejected);

        let missing_tag = exec(
            &mut session,
            "bibliography.insertCitation",
            json!({ "paragraphId": p0.0, "offset": 0, "tag": "MissingTag" }),
        )
        .unwrap_err();
        assert!(matches!(
            missing_tag,
            crate::error::CommandError::Rejected(rocx_store::StoreRejection::InvalidArgs(_))
        ));
        assert_eq!(missing_tag.control_error_code(), ControlErrorCode::Rejected);

        exec(
            &mut session,
            "bibliography.upsertSource",
            json!({
                "tag": "Ref1",
                "sourceType": "Report",
                "title": "Technical Specification",
                "authors": [{ "corporate": "Acme Consortium" }],
                "year": "2025",
                "publisher": "Acme",
                "url": "https://example.org/spec"
            }),
        )
        .unwrap();
        let listed = exec(&mut session, "bibliography.listSources", json!({})).unwrap();
        assert_eq!(listed.data["selectedStyle"], "apa");
        assert_eq!(listed.data["sources"].as_array().unwrap().len(), 1);
        assert_eq!(listed.data["sources"][0]["tag"], "Ref1");

        exec(
            &mut session,
            "bibliography.insertCitation",
            json!({ "paragraphId": p0.0, "offset": 0, "tag": "Ref1" }),
        )
        .unwrap();
        let bib_res = exec(
            &mut session,
            "bibliography.insertBibliography",
            json!({ "insertAfterParagraphId": p0.0, "title": "Bibliography" }),
        )
        .unwrap();
        let bib_id = rocx_contracts::NodeId(bib_res.data["bibliographyId"].as_u64().unwrap());

        // Enforce ReadOnly: listSources remains allowed, all mutations blocked cleanly.
        exec(
            &mut session,
            "review.setDocumentProtection",
            json!({ "edit": "readOnly", "enforced": true }),
        )
        .unwrap();
        assert!(exec(&mut session, "bibliography.listSources", json!({})).is_ok());
        for (cmd_id, payload) in [
            (
                "bibliography.upsertSource",
                json!({ "tag": "Ref2", "title": "Blocked" }),
            ),
            ("bibliography.deleteSource", json!({ "tag": "Ref1" })),
            ("bibliography.setStyle", json!({ "style": "ieee" })),
            (
                "bibliography.insertCitation",
                json!({ "paragraphId": p0.0, "offset": 0, "tag": "Ref1" }),
            ),
            (
                "bibliography.insertBibliography",
                json!({ "insertAfterParagraphId": p0.0 }),
            ),
            (
                "bibliography.updateBibliography",
                json!({ "bibliographyId": bib_id.0 }),
            ),
        ] {
            let err = exec(&mut session, cmd_id, payload)
                .expect_err(&format!("{cmd_id} must fail under ReadOnly"));
            assert!(matches!(
                err,
                crate::error::CommandError::Rejected(rocx_store::StoreRejection::DocumentProtected)
            ));
            assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
        }

        // Lift protection and verify deleteSource + updateBibliography + atomic undo/redo.
        exec(
            &mut session,
            "review.setDocumentProtection",
            json!({ "edit": "none", "enforced": false }),
        )
        .unwrap();
        exec(
            &mut session,
            "bibliography.deleteSource",
            json!({ "tag": "Ref1" }),
        )
        .unwrap();
        let upd = exec(&mut session, "bibliography.updateBibliography", json!({})).unwrap();
        assert_eq!(upd.data["updatedCount"], json!(1));
        assert!(
            rocx_store::read_bibliography_from_package(session.package())
                .sources
                .is_empty()
        );
        rocx_store::validate_package_invariants(session.package()).expect("invariants valid");

        // Undo through delete + protection toggles restores Ref1 cleanly without orphaned parts.
        while session.undo().is_some() {}
        rocx_store::validate_package_invariants(session.package()).expect("invariants after undo");
        assert!(
            rocx_store::read_bibliography_from_package(session.package())
                .sources
                .is_empty()
        );
        while session.redo().is_some() {}
        rocx_store::validate_package_invariants(session.package()).expect("invariants after redo");
    }

    #[test]
    fn update_all_and_update_bibliography_skip_locked_and_revision_sdts_while_updating_unlocked() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Body intro</w:t></w:r></w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="101"/><w:docPartObj><w:docPartGallery w:val="Bibliography"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:pPr><w:pStyle w:val="BibliographyHeading"/></w:pPr><w:r><w:t>References</w:t></w:r></w:p>
                            <w:p><w:pPr><w:pStyle w:val="Bibliography"/></w:pPr><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> BIBLIOGRAPHY </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Stale unlocked</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                        </w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="102"/><w:lock w:val="contentLocked"/><w:docPartObj><w:docPartGallery w:val="Bibliography"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:pPr><w:pStyle w:val="BibliographyHeading"/></w:pPr><w:r><w:t>Locked Refs</w:t></w:r></w:p>
                            <w:p><w:pPr><w:pStyle w:val="Bibliography"/></w:pPr><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> BIBLIOGRAPHY </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Stale locked</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                        </w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="103"/><w:docPartObj><w:docPartGallery w:val="Bibliography"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:pPr><w:pStyle w:val="BibliographyHeading"/></w:pPr><w:r><w:t>Rev Refs</w:t></w:r></w:p>
                            <w:p><w:pPr><w:pStyle w:val="Bibliography"/></w:pPr><w:ins w:id="50" w:author="Editor" w:date="2026-01-01T00:00:00Z"><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> BIBLIOGRAPHY </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Stale revision</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:ins></w:p>
                        </w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        let body = session
            .package()
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .unwrap();
        let top_sdts: Vec<_> = body
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("sdt"))
            .map(|e| e.id)
            .collect();
        assert_eq!(top_sdts.len(), 3);
        let unlocked_id = top_sdts[0];
        let locked_id = top_sdts[1];
        let rev_id = top_sdts[2];

        exec(
            &mut session,
            "bibliography.upsertSource",
            json!({
                "tag": "Zeta24",
                "sourceType": "Book",
                "title": "First Edition",
                "authors": [{ "first": "Alice", "middle": "", "last": "Zeta" }],
                "year": "2024",
                "publisher": "Acme"
            }),
        )
        .unwrap();
        exec(
            &mut session,
            "bibliography.setStyle",
            json!({ "style": "ieee" }),
        )
        .unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        exec(
            &mut session,
            "bibliography.insertCitation",
            json!({ "paragraphId": p0.0, "offset": 0, "tag": "Zeta24" }),
        )
        .unwrap();

        // Target-less bibliography.updateBibliography must skip locked & revision SDTs and update unlocked.
        let upd = exec(&mut session, "bibliography.updateBibliography", json!({}))
            .expect("target-less updateBibliography must skip locked/rev SDTs");
        assert_eq!(upd.data["updatedCount"], json!(1));
        assert!(
            extract_sdt_content_paragraph_texts(session.package().main_part(), unlocked_id)
                .iter()
                .any(|t| t.contains("First Edition")),
            "unlocked bibliography must update"
        );
        assert_eq!(
            extract_sdt_content_paragraph_texts(session.package().main_part(), locked_id),
            vec!["Locked Refs", "Stale locked"]
        );
        assert_eq!(
            extract_sdt_content_paragraph_texts(session.package().main_part(), rev_id),
            vec!["Rev Refs", "Stale revision"]
        );

        // Update source title and verify fields.updateAll also updates only the unlocked SDT without aborting.
        exec(
            &mut session,
            "bibliography.upsertSource",
            json!({
                "tag": "Zeta24",
                "sourceType": "Book",
                "title": "Second Edition",
                "authors": [{ "first": "Alice", "middle": "", "last": "Zeta" }],
                "year": "2024",
                "publisher": "Acme"
            }),
        )
        .unwrap();
        exec(&mut session, "fields.updateAll", json!({}))
            .expect("fields.updateAll must skip locked/rev SDTs without aborting");
        assert!(
            extract_sdt_content_paragraph_texts(session.package().main_part(), unlocked_id)
                .iter()
                .any(|t| t.contains("Second Edition")),
            "unlocked bibliography must reflect updated source via fields.updateAll"
        );
        assert_eq!(
            extract_sdt_content_paragraph_texts(session.package().main_part(), locked_id),
            vec!["Locked Refs", "Stale locked"]
        );
        assert_eq!(
            extract_sdt_content_paragraph_texts(session.package().main_part(), rev_id),
            vec!["Rev Refs", "Stale revision"]
        );

        // Explicit bibliographyId targeting locked or revision-wrapped SDTs must still reject.
        let err_locked = exec(
            &mut session,
            "bibliography.updateBibliography",
            json!({ "bibliographyId": locked_id.0 }),
        )
        .unwrap_err();
        assert!(matches!(
            err_locked,
            crate::error::CommandError::Rejected(rocx_store::StoreRejection::ContentControlLocked)
        ));
        let err_rev = exec(
            &mut session,
            "bibliography.updateBibliography",
            json!({ "bibliographyId": rev_id.0 }),
        )
        .unwrap_err();
        assert!(matches!(
            err_rev,
            crate::error::CommandError::Rejected(
                rocx_store::StoreRejection::TrackedChangesUnsupported
            )
        ));
    }

    #[test]
    fn master_compile_book_enforces_sandbox_cycle_and_depth_caps() {
        use rocx_contracts::ControlErrorCode;

        let dir = temp_master_dir("sandbox_cycle_depth");
        let outside_dir = temp_master_dir("outside");
        let ch1_path = dir.join("ch1.docx");
        let master_path = dir.join("master.docx");
        let nested_path = dir.join("nested.docx");
        let outside_path = outside_dir.join("secret.docx");
        let bad_ext_path = dir.join("notes.txt");

        std::fs::write(&bad_ext_path, b"not docx").unwrap();
        write_chapter_docx(&ch1_path, "Chapter One Body");
        write_chapter_docx(&outside_path, "Outside Secret");
        write_master_with_subdoc_docx(&nested_path, "Nested Lead", "ch1.docx");

        let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
        let mut session = EditorSession::new_blank(crate::SessionConfig {
            sandbox: sandbox.clone(),
            ..crate::SessionConfig::default()
        })
        .unwrap();
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Book Title" }),
        )
        .unwrap();
        exec(
            &mut session,
            "file.saveAs",
            json!({ "path": master_path.to_string_lossy() }),
        )
        .unwrap();

        // 1. Insert valid relative subdoc and verify compileBook works.
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "ch1.docx" }),
        )
        .unwrap();
        let listed = exec(&mut session, "master.listSubDocuments", json!({})).unwrap();
        assert_eq!(listed.data["count"], json!(1));
        assert_eq!(
            listed.data["subDocuments"][0]["targetPath"],
            json!("ch1.docx")
        );

        let out_book = dir.join("compiled.docx");
        let compiled = exec(
            &mut session,
            "master.compileBook",
            json!({
                "outputPath": out_book.to_string_lossy(),
                "insertChapterSectionBreaks": true
            }),
        )
        .unwrap();
        assert_eq!(compiled.data["chapterCount"], json!(1));
        assert!(compiled.data["pageCount"].as_u64().unwrap_or(0) >= 1);
        assert!(out_book.exists());

        // 2. Reject outside sandbox path on compileBook / insertSubDocument.
        let r_id = listed.data["subDocuments"][0]["relId"]
            .as_str()
            .unwrap()
            .to_owned();
        exec(
            &mut session,
            "master.removeSubDocument",
            json!({ "relId": r_id }),
        )
        .unwrap();

        assert_eq!(
            exec(
                &mut session,
                "master.insertSubDocument",
                json!({ "targetPath": "../outside/secret.docx" }),
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::Rejected
        );
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": outside_path.to_string_lossy() }),
        )
        .unwrap();
        assert!(matches!(
            exec(&mut session, "master.compileBook", json!({})).unwrap_err(),
            crate::error::CommandError::SandboxViolation(_)
        ));
        let outside_rel = exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["subDocuments"][0]["relId"]
            .as_str()
            .unwrap()
            .to_owned();
        exec(
            &mut session,
            "master.removeSubDocument",
            json!({ "relId": outside_rel }),
        )
        .unwrap();

        // 3. Reject self-cycle (master -> master) and nested depth > 1 (master -> nested -> ch1).
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "master.docx" }),
        )
        .unwrap();
        assert!(exec(&mut session, "master.compileBook", json!({})).is_err());
        let cyc_rel = exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["subDocuments"][0]["relId"]
            .as_str()
            .unwrap()
            .to_owned();
        exec(
            &mut session,
            "master.removeSubDocument",
            json!({ "relId": cyc_rel }),
        )
        .unwrap();

        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "nested.docx" }),
        )
        .unwrap();
        assert!(exec(&mut session, "master.compileBook", json!({})).is_err());

        // 4. Reject non-.docx target on insertSubDocument.
        assert!(
            exec(
                &mut session,
                "master.insertSubDocument",
                json!({ "targetPath": "notes.txt" }),
            )
            .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside_dir);
    }

    fn temp_master_dir(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir =
            std::env::temp_dir().join(format!("rocx_m17_t10_{tag}_{}_{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let s = dir.to_string_lossy();
        std::path::PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s))
    }

    fn write_chapter_docx(path: &std::path::Path, text: &str) {
        let mut s = EditorSession::new_blank(crate::SessionConfig::default()).unwrap();
        exec(&mut s, "edit.insertText", json!({ "text": text })).unwrap();
        let bytes = s.package().to_bytes().unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn write_master_with_subdoc_docx(path: &std::path::Path, text: &str, target: &str) {
        let mut s = EditorSession::new_blank(crate::SessionConfig::default()).unwrap();
        exec(&mut s, "edit.insertText", json!({ "text": text })).unwrap();
        s.apply_lifecycle_op(
            &rocx_store::LifecycleOp::InsertSubDocument {
                insert_after_block_id: None,
                target_path: target.to_owned(),
            },
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
        let bytes = s.package().to_bytes().unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn master_unlink_reorder_inplace_compile_refreshes_fields_and_caps() {
        let dir = temp_master_dir("unlink_reorder_caps");
        let ch1_path = dir.join("ch1.docx");
        let ch2_path = dir.join("ch2.docx");
        write_chapter_docx(&ch1_path, "Alpha Chapter");
        write_chapter_docx(&ch2_path, "Beta Chapter");

        let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
        let mut session = EditorSession::new_blank(crate::SessionConfig {
            sandbox,
            ..crate::SessionConfig::default()
        })
        .unwrap();
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "TOC Lead" }),
        )
        .unwrap();
        let master_path = dir.join("book.docx");
        exec(
            &mut session,
            "file.saveAs",
            json!({ "path": master_path.to_string_lossy() }),
        )
        .unwrap();

        exec(&mut session, "insert.toc", json!({})).unwrap();
        let c1 = exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "ch1.docx" }),
        )
        .unwrap();
        let c2 = exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "ch2.docx" }),
        )
        .unwrap();
        let r1 = c1.data["relId"].as_str().unwrap().to_owned();
        let r2 = c2.data["relId"].as_str().unwrap().to_owned();

        exec(
            &mut session,
            "master.reorderSubDocuments",
            json!({ "relIds": [r2, r1] }),
        )
        .unwrap();
        let listed = exec(&mut session, "master.listSubDocuments", json!({})).unwrap();
        assert_eq!(
            listed.data["subDocuments"][0]["targetPath"],
            json!("ch2.docx")
        );
        assert_eq!(
            listed.data["subDocuments"][1]["targetPath"],
            json!("ch1.docx")
        );

        // Unlink ch2 inline, then undo cleanly.
        exec(
            &mut session,
            "master.unlinkSubDocument",
            json!({ "relId": r2, "insertSectionBreak": true }),
        )
        .unwrap();
        assert_eq!(
            exec(&mut session, "master.listSubDocuments", json!({}))
                .unwrap()
                .data["count"],
            json!(1)
        );
        assert!(session.undo().is_some());
        assert_eq!(
            exec(&mut session, "master.listSubDocuments", json!({}))
                .unwrap()
                .data["count"],
            json!(2)
        );

        // Compile in-place + single atomic undo/redo.
        let pre_subdocs = exec(&mut session, "master.listSubDocuments", json!({}))
            .unwrap()
            .data["subDocuments"]
            .clone();
        let inplace = exec(
            &mut session,
            "master.compileBook",
            json!({ "insertChapterSectionBreaks": true }),
        )
        .unwrap();
        assert_eq!(inplace.data["chapterCount"], json!(2));
        assert_eq!(inplace.data["replacedActiveDocument"], json!(true));
        assert_eq!(
            exec(&mut session, "master.listSubDocuments", json!({}))
                .unwrap()
                .data["count"],
            json!(0)
        );
        let compiled_text = exec(&mut session, "doc.getText", json!({})).unwrap();
        assert!(
            compiled_text.data["text"]
                .as_str()
                .unwrap_or("")
                .contains("Beta Chapter")
        );
        assert!(
            compiled_text.data["text"]
                .as_str()
                .unwrap_or("")
                .contains("Alpha Chapter")
        );
        assert!(session.undo().is_some());
        assert_eq!(
            exec(&mut session, "master.listSubDocuments", json!({}))
                .unwrap()
                .data["subDocuments"],
            pre_subdocs
        );
        assert!(session.redo().is_some());
        assert_eq!(
            exec(&mut session, "master.listSubDocuments", json!({}))
                .unwrap()
                .data["count"],
            json!(0)
        );

        // 65th chapter hits MAX_MASTER_SUBDOCS cap.
        let mut cap_session = EditorSession::new_blank(crate::SessionConfig::default()).unwrap();
        for idx in 0..rocx_store::MAX_MASTER_SUBDOCS {
            let p = format!("ch_{idx}.docx");
            exec(
                &mut cap_session,
                "master.insertSubDocument",
                json!({ "targetPath": p }),
            )
            .unwrap();
        }
        assert!(
            exec(
                &mut cap_session,
                "master.insertSubDocument",
                json!({ "targetPath": "ch_64.docx" })
            )
            .is_err()
        );

        // Aggregate > 64 MiB payload cap test via 60 chapters x ~1.15 MiB.
        assert_aggregate_payload_cap(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn assert_aggregate_payload_cap(dir: &std::path::Path) {
        let big_path = dir.join("big.docx");
        let mut big = EditorSession::new_blank(crate::SessionConfig::default()).unwrap();
        let mut seed = 0x1234_5678_9abc_def0_u64;
        let mut buf = String::with_capacity(1_150_000);
        for _ in 0..(1_150_000 / 8) {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            for shift in [0, 8, 16, 24, 32, 40, 48, 56] {
                let ch = (b'A' + (((seed >> shift) as u8) % 26)) as char;
                buf.push(ch);
            }
        }
        exec(&mut big, "edit.insertText", json!({ "text": buf })).unwrap();
        std::fs::write(&big_path, big.package().to_bytes().unwrap()).unwrap();

        let sandbox =
            crate::PathSandbox::confined(vec![dir.to_path_buf()], vec![dir.to_path_buf()]);
        let mut sess = EditorSession::new_blank(crate::SessionConfig {
            sandbox,
            ..crate::SessionConfig::default()
        })
        .unwrap();
        exec(
            &mut sess,
            "file.saveAs",
            json!({ "path": dir.join("cap_master.docx").to_string_lossy() }),
        )
        .unwrap();
        for _ in 0..60 {
            exec(
                &mut sess,
                "master.insertSubDocument",
                json!({ "targetPath": "big.docx" }),
            )
            .unwrap();
        }
        let err = exec(&mut sess, "master.compileBook", json!({})).unwrap_err();
        assert!(matches!(
            err,
            crate::error::CommandError::PayloadTooLarge(_)
        ));
    }

    #[test]
    fn master_compile_book_rejects_zip_bomb_during_inflation_under_aggregate_cap() {
        let dir = temp_master_dir("zip_inflation_cap");
        let ch1_path = dir.join("ch1_big.docx");
        let ch2_path = dir.join("ch2_big.docx");

        // Build ~35.2 MiB uncompressed chapter that compresses to ~5.5 MiB (ratio ~6.4 <= 100),
        // so each chapter individually opens cleanly under ResourceLimits::DEFAULT.
        let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
        let mut block = String::with_capacity(32 * 1024);
        for _ in 0..(8 * 1024 / 8) {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            for shift in [0, 8, 16, 24, 32, 40, 48, 56] {
                let ch = (b'A' + (((seed >> shift) as u8) % 26)) as char;
                block.push(ch);
            }
        }
        block.extend(std::iter::repeat_n('A', 24 * 1024));

        let mut big_text = String::with_capacity(block.len() * 1100);
        for _ in 0..1100 {
            big_text.push_str(&block);
        }
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>{big_text}</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let zip_bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        assert!(
            zip_bytes.len() < 20 * 1024 * 1024,
            "compressed zip must remain well under 64 MiB"
        );
        // Verify single chapter inflates cleanly under default limits.
        let _ = OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT)
            .expect("individual chapter inflates cleanly");

        std::fs::write(&ch1_path, &zip_bytes).unwrap();
        std::fs::write(&ch2_path, &zip_bytes).unwrap();

        let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
        let mut sess = EditorSession::new_blank(SessionConfig {
            sandbox,
            ..SessionConfig::default()
        })
        .unwrap();
        exec(
            &mut sess,
            "file.saveAs",
            json!({ "path": dir.join("master.docx").to_string_lossy() }),
        )
        .unwrap();
        exec(
            &mut sess,
            "master.insertSubDocument",
            json!({ "targetPath": "ch1_big.docx" }),
        )
        .unwrap();
        exec(
            &mut sess,
            "master.insertSubDocument",
            json!({ "targetPath": "ch2_big.docx" }),
        )
        .unwrap();

        let err = exec(&mut sess, "master.compileBook", json!({})).unwrap_err();
        assert!(
            matches!(
                err,
                CommandError::PayloadTooLarge(ref msg)
                    if msg.contains("max_package_bytes") || msg.contains("max_part_bytes")
            ),
            "expected OoxmlPackage::from_bytes to reject during ZIP inflation within clamped remaining budget, got: {err:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn master_compile_book_output_path_succeeds_under_protection_and_tracking() {
        use rocx_store::{
            DocumentProtectionEdit, LifecycleOp, StoreRejection, TransactionOptions,
            package_has_subdocs,
        };
        let dir = temp_master_dir("protected_export");
        let ch1_path = dir.join("ch1.docx");
        write_chapter_docx(&ch1_path, "Protected Export Chapter");

        let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
        let mut sess = EditorSession::new_blank(SessionConfig {
            sandbox,
            ..SessionConfig::default()
        })
        .unwrap();
        exec(
            &mut sess,
            "edit.insertText",
            json!({ "text": "Cover Lead" }),
        )
        .unwrap();
        exec(&mut sess, "insert.pageField", json!({ "kind": "page" })).unwrap();
        exec(
            &mut sess,
            "file.saveAs",
            json!({ "path": dir.join("master.docx").to_string_lossy() }),
        )
        .unwrap();
        exec(
            &mut sess,
            "master.insertSubDocument",
            json!({ "targetPath": "ch1.docx" }),
        )
        .unwrap();

        let modes: [(&str, Option<DocumentProtectionEdit>, bool, bool); 5] = [
            (
                "readonly",
                Some(DocumentProtectionEdit::ReadOnly),
                false,
                true,
            ),
            (
                "comments",
                Some(DocumentProtectionEdit::Comments),
                false,
                true,
            ),
            ("forms", Some(DocumentProtectionEdit::Forms), false, true),
            (
                "tracked_prot",
                Some(DocumentProtectionEdit::TrackedChanges),
                true,
                false,
            ),
            ("track_only", None, true, false),
        ];

        for (label, prot_edit, track_on, expect_doc_prot) in modes {
            // Reset protection & tracking on master before configuring mode.
            sess.apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::None,
                    enforced: false,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
            sess.transact_story(
                StoryScope::Body,
                vec![rocx_store::TreeDocOp::SetTrackRevisions { enabled: false }],
                TransactionOptions::interactive(),
            )
            .unwrap();

            if track_on {
                sess.transact_story(
                    StoryScope::Body,
                    vec![rocx_store::TreeDocOp::SetTrackRevisions { enabled: true }],
                    TransactionOptions::interactive(),
                )
                .unwrap();
            }
            if let Some(edit) = prot_edit {
                sess.apply_lifecycle_op(
                    &LifecycleOp::SetDocumentProtection {
                        edit,
                        enforced: true,
                        formatting_restrictions: None,
                    },
                    TransactionOptions::interactive(),
                )
                .unwrap();
            }

            let out_path = dir.join(format!("out_{label}.docx"));
            let outcome = exec(
                &mut sess,
                "master.compileBook",
                json!({ "outputPath": out_path.to_string_lossy() }),
            )
            .unwrap_or_else(|e| panic!("outputPath compileBook failed under {label}: {e:?}"));
            assert!(
                !outcome.changed,
                "{label}: outputPath export must not mutate master"
            );
            assert_eq!(outcome.data["replacedActiveDocument"], json!(false));
            assert!(out_path.exists(), "{label}: exported book must exist");

            let out_bytes = std::fs::read(&out_path).unwrap();
            let (exported_pkg, _) =
                OoxmlPackage::from_bytes(&out_bytes, &ResourceLimits::DEFAULT).unwrap();
            assert!(!package_has_subdocs(&exported_pkg));
            assert_eq!(
                exec(&mut sess, "master.listSubDocuments", json!({}))
                    .unwrap()
                    .data["count"],
                json!(1),
                "{label}: master must retain subdocument link"
            );

            // In-place compileBook (no outputPath) and invalid/non-export payloads must still reject
            // with protection/tracking errors rather than BadRequest/SandboxViolation.
            let reject_payloads = [
                json!({}),
                json!({ "outputPath": null }),
                json!({ "outputPath": "" }),
                json!({ "outputPath": "   " }),
                json!({ "outputPath": 123 }),
                json!({ "outputPath": out_path.to_string_lossy(), "extra": 1 }),
                json!({
                    "outputPath": out_path.to_string_lossy(),
                    "insertChapterSectionBreaks": "bad"
                }),
            ];
            for payload in reject_payloads {
                let err = exec(&mut sess, "master.compileBook", payload.clone()).unwrap_err();
                if expect_doc_prot {
                    assert!(
                        matches!(
                            err,
                            CommandError::Rejected(StoreRejection::DocumentProtected)
                        ),
                        "{label}: payload {payload} expected DocumentProtected, got {err:?}"
                    );
                } else {
                    assert!(
                        matches!(
                            err,
                            CommandError::Rejected(StoreRejection::TrackedChangesUnsupported)
                        ),
                        "{label}: payload {payload} expected TrackedChangesUnsupported, got {err:?}"
                    );
                }
            }
        }

        // On an unlocked/untracked master, empty/whitespace outputPath is BadRequest,
        // while `"outputPath": null` performs an in-place compile.
        sess.apply_lifecycle_op(
            &LifecycleOp::SetDocumentProtection {
                edit: DocumentProtectionEdit::None,
                enforced: false,
                formatting_restrictions: None,
            },
            TransactionOptions::interactive(),
        )
        .unwrap();
        sess.transact_story(
            StoryScope::Body,
            vec![rocx_store::TreeDocOp::SetTrackRevisions { enabled: false }],
            TransactionOptions::interactive(),
        )
        .unwrap();
        assert!(matches!(
            exec(&mut sess, "master.compileBook", json!({ "outputPath": "" })).unwrap_err(),
            CommandError::BadRequest(_)
        ));
        assert!(matches!(
            exec(
                &mut sess,
                "master.compileBook",
                json!({ "outputPath": "   " })
            )
            .unwrap_err(),
            CommandError::BadRequest(_)
        ));
        let null_out = exec(
            &mut sess,
            "master.compileBook",
            json!({ "outputPath": null }),
        )
        .unwrap();
        assert_eq!(null_out.data["replacedActiveDocument"], json!(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn convert_text_to_table_rejects_selection_spanning_subdoc() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdSub1" Type="{}" Target="ch1.docx" TargetMode="External"/></Relationships>"#,
            rocx_store::REL_TYPE_SUBDOCUMENT
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{}" ><w:body>
                <w:p><w:r><w:t>A,B</w:t></w:r></w:p>
                <w:subDoc r:id="rIdSub1"/>
                <w:p><w:r><w:t>C,D</w:t></w:r></w:p>
                <w:p/>
            </w:body></w:document>"#,
            rocx_store::RELS_NS
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let part_id = session.package().main_part_id().clone();
        let paras = session.store().body().index().paragraphs().to_vec();
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: paras[0],
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: paras[1],
                        utf16_offset: 3,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let err = exec(
            &mut session,
            "table.convertTextToTable",
            json!({ "separator": "comma" }),
        )
        .unwrap_err();
        assert!(matches!(
            err,
            CommandError::Rejected(rocx_store::StoreRejection::InvalidOperation(_))
        ));
    }

    #[test]
    fn master_document_nested_relative_subdoc_and_junction_canonicalization() {
        let dir = temp_master_dir("nested_rel_subdoc");
        let chapters_dir = dir.join("chapters");
        let outside_dir = temp_master_dir("nested_rel_outside");
        std::fs::create_dir_all(&chapters_dir).unwrap();
        let nested_ch = chapters_dir.join("ch1.docx");
        let outside_ch = outside_dir.join("secret.docx");
        let master_path = dir.join("master.docx");
        let out_book = dir.join("compiled.docx");
        write_chapter_docx(&nested_ch, "Nested Chapter Body");
        write_chapter_docx(&outside_ch, "Outside Secret Body");

        let junc_dir = dir.join("junc_out");
        #[cfg(windows)]
        {
            let output = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &junc_dir.to_string_lossy(),
                    &outside_dir.to_string_lossy(),
                ])
                .output()
                .unwrap();
            assert!(output.status.success());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside_dir, &junc_dir).unwrap();
        }

        let sandbox = crate::PathSandbox::confined(vec![dir.clone()], vec![dir.clone()]);
        let mut session = EditorSession::new_blank(crate::SessionConfig {
            sandbox,
            ..crate::SessionConfig::default()
        })
        .unwrap();
        exec(
            &mut session,
            "file.saveAs",
            json!({ "path": master_path.to_string_lossy() }),
        )
        .unwrap();

        // Verify canonicalized relative path uses native separators and rejects empty/./leading-slash segments.
        let resolved_nested =
            super::resolve_subdoc_candidate_path(&session, "chapters/ch1.docx").unwrap();
        #[cfg(windows)]
        assert!(
            !resolved_nested.to_string_lossy().contains('/'),
            "Windows verbatim path must not contain forward slashes: {}",
            resolved_nested.display()
        );
        let resolved_curdir =
            super::resolve_subdoc_candidate_path(&session, "chapters/./ch1.docx").unwrap();
        assert_eq!(resolved_curdir, resolved_nested);
        for bad_rel in [
            "chapters//ch1.docx",
            "\\ch1.docx",
            "/ch1.docx",
            "C:ch1.docx",
        ] {
            assert!(
                super::resolve_subdoc_candidate_path(&session, bad_rel).is_err(),
                "malformed relative subdoc `{bad_rel}` must be rejected"
            );
        }

        let ins = exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "chapters/ch1.docx" }),
        )
        .unwrap();
        let rel_id = ins.data["relId"].as_str().unwrap().to_owned();
        let compiled = exec(
            &mut session,
            "master.compileBook",
            json!({ "outputPath": out_book.to_string_lossy() }),
        )
        .expect("nested relative chapters/ch1.docx compileBook must succeed in confined sandbox");
        assert_eq!(compiled.data["chapterCount"], json!(1));
        assert!(out_book.exists());

        exec(
            &mut session,
            "master.unlinkSubDocument",
            json!({ "relId": rel_id }),
        )
        .expect("nested relative chapters/ch1.docx unlinkSubDocument must succeed");

        // Junction path must fail via junction canonicalization escape check (not ERROR_INVALID_NAME).
        let junc_ins = exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "junc_out/secret.docx" }),
        )
        .unwrap();
        let junc_rel = junc_ins.data["relId"].as_str().unwrap().to_owned();
        let junc_err = exec(&mut session, "master.compileBook", json!({})).unwrap_err();
        assert!(
            matches!(&junc_err, CommandError::SandboxViolation(msg) if msg.contains("outside confined read roots")),
            "expected junction canonicalization escape rejection, got {junc_err:?}"
        );
        exec(
            &mut session,
            "master.removeSubDocument",
            json!({ "relId": junc_rel }),
        )
        .unwrap();

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn citation_switch_before_tag_and_bibliographies_gallery_parity() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:r><w:t xml:space="preserve">Lead keyword </w:t></w:r>
                        <w:fldSimple w:instr=" CITATION \l 1033 Alpha19 "><w:r><w:t>[?]</w:t></w:r></w:fldSimple>
                        <w:r><w:t xml:space="preserve"> and </w:t></w:r>
                        <w:fldSimple w:instr=" CITATION \p &quot;4&quot; \l 1033 \t Beta20 "><w:r><w:t>[?]</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="201"/><w:docPartObj><w:docPartGallery w:val="Bibliographies"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:pPr><w:pStyle w:val="BibliographyHeading"/></w:pPr><w:r><w:t>Works Cited</w:t></w:r></w:p>
                            <w:p><w:r><w:t>keyword stale entry</w:t></w:r></w:p>
                        </w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="202"/></w:sdtPr>
                        <w:sdtContent>
                            <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> BIBLIOGRAPHY </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>keyword empty bib</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                        </w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        for (tag, last, title, year) in [
            ("Beta20", "Beta", "Second Paper", "2020"),
            ("Alpha19", "Alpha", "First Paper", "2019"),
        ] {
            exec(
                &mut session,
                "bibliography.upsertSource",
                json!({
                    "tag": tag,
                    "sourceType": "Book",
                    "title": title,
                    "authors": [{ "first": "A", "last": last }],
                    "year": year,
                }),
            )
            .unwrap();
        }
        exec(
            &mut session,
            "bibliography.setStyle",
            json!({ "style": "ieee" }),
        )
        .unwrap();

        let dir = temp_master_dir("conc_bib_plural");
        let conc_path = dir.join("conc.txt");
        std::fs::write(&conc_path, "keyword\tIndex:Keyword\n").unwrap();
        let conc_res = exec(
            &mut session,
            "index.applyConcordance",
            json!({ "path": conc_path.to_string_lossy() }),
        )
        .unwrap();
        assert_eq!(
            conc_res.data["markedCount"],
            json!(1),
            "concordance must mark body intro once and skip both Bibliographies gallery SDT and BIBLIOGRAPHY-instr SDT"
        );

        exec(&mut session, "fields.updateAll", json!({})).unwrap();
        let body_sdts: Vec<_> = session.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("sdt"))
            .map(|e| e.id)
            .collect();
        let plural_texts =
            extract_sdt_content_paragraph_texts(session.package().main_part(), body_sdts[0]);
        assert!(
            plural_texts
                .iter()
                .any(|t| t.starts_with("[1]") && t.contains("First Paper")),
            "Bibliographies gallery SDT must update via fields.updateAll: {plural_texts:?}"
        );
        assert!(
            plural_texts
                .iter()
                .any(|t| t.starts_with("[2]") && t.contains("Second Paper")),
            "Bibliographies gallery SDT must order cited sources [1],[2]: {plural_texts:?}"
        );

        // Verify bibliography.updateBibliography also handles docPartGallery="Bibliographies".
        exec(
            &mut session,
            "bibliography.upsertSource",
            json!({
                "tag": "Alpha19",
                "sourceType": "Book",
                "title": "First Paper Rev2",
                "authors": [{ "first": "A", "last": "Alpha" }],
                "year": "2019",
            }),
        )
        .unwrap();
        let bib_upd = exec(&mut session, "bibliography.updateBibliography", json!({})).unwrap();
        assert!(bib_upd.data["updatedCount"].as_u64().unwrap_or(0) >= 1);
        let plural_texts2 =
            extract_sdt_content_paragraph_texts(session.package().main_part(), body_sdts[0]);
        assert!(
            plural_texts2.iter().any(|t| t.contains("First Paper Rev2")),
            "bibliography.updateBibliography must update Bibliographies gallery SDT: {plural_texts2:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fields_update_all_skips_locked_revision_and_forms_protected_targets_while_updating_unlocked()
    {
        let rels_ns = rocx_store::RELS_NS;
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{rels_ns}">
                <w:body>
                    <w:p>
                        <w:bookmarkStart w:id="10" w:name="TargetBm"/><w:r><w:t>Fresh Target</w:t></w:r><w:bookmarkEnd w:id="10"/>
                        <w:r><w:xe w:val="Alpha"/></w:r>
                    </w:p>
                    <w:p>
                        <w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>Sec1StaleRef</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>10</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:fldSimple w:instr=" =A1*2 "><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="301"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o &quot;1-3&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Sec1StaleToc</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:p><w:pPr><w:sectPr/></w:pPr></w:p>

                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Sec2 Heading</w:t></w:r></w:p>
                    <w:p>
                        <w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>Sec2StaleRef</w:t></w:r></w:fldSimple>
                    </w:p>
                    <w:p>
                        <w:sdt>
                            <w:sdtPr><w:id w:val="302"/><w:lock w:val="contentLocked"/></w:sdtPr>
                            <w:sdtContent><w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>LockedInlineRef</w:t></w:r></w:fldSimple></w:sdtContent>
                        </w:sdt>
                        <w:ins w:id="88" w:author="Ed" w:date="2026-01-01T00:00:00Z">
                            <w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>RevInlineRef</w:t></w:r></w:fldSimple>
                        </w:ins>
                    </w:p>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>7</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:fldSimple w:instr=" =A1*3 "><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:tbl>
                        <w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr>
                            <w:tc><w:p><w:r><w:t>7</w:t></w:r></w:p></w:tc>
                            <w:tc><w:p><w:sdt><w:sdtPr><w:id w:val="303"/><w:lock w:val="sdtLocked"/></w:sdtPr><w:sdtContent><w:r><w:t>9</w:t></w:r></w:sdtContent></w:sdt><w:fldSimple w:instr=" =A1*4 "><w:r><w:t>0</w:t></w:r></w:fldSimple></w:p></w:tc>
                        </w:tr>
                    </w:tbl>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="304"/><w:lock w:val="contentLocked"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o &quot;1-3&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>LockedToc</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="305"/><w:docPartObj><w:docPartGallery w:val="Table of Contents"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> TOC \o &quot;1-3&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>UnlockedToc</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="306"/><w:docPartObj><w:docPartGallery w:val="Index"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:ins w:id="89" w:author="Ed" w:date="2026-01-01T00:00:00Z"><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> INDEX \c &quot;2&quot; \h &quot;A&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>RevIndex</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:ins></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sdt>
                        <w:sdtPr><w:id w:val="307"/><w:docPartObj><w:docPartGallery w:val="Index"/></w:docPartObj></w:sdtPr>
                        <w:sdtContent><w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> INDEX \c &quot;2&quot; \h &quot;A&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>UnlockedIndex</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p></w:sdtContent>
                    </w:sdt>
                    <w:sectPr><w:headerReference w:type="default" r:id="r3"/><w:formProt w:val="0"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:fldSimple w:instr=" REF TargetBm "><w:r><w:t>HdrFormsProtected</w:t></w:r></w:fldSimple></w:p></w:hdr>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{}"/></Types>"#,
            rocx_store::CONTENT_TYPE_HEADER
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{}" Target="header1.xml"/></Relationships>"#,
            rocx_store::REL_TYPE_HEADER
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style></w:styles>"#
        );
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/header1.xml".to_owned(), hdr.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let part_id = session.package().main_part_id().clone();
        // Place selection inside unprotected Section 2 (`Sec2 Heading`).
        let sec2_p = session
            .store()
            .body()
            .index()
            .paragraphs()
            .iter()
            .copied()
            .find(|&pid| {
                rocx_store::ops::find_element_in_part(session.package().main_part(), pid)
                    .is_some_and(|e| super::project_final_paragraph_text(e) == "Sec2 Heading")
            })
            .unwrap();
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: sec2_p,
                    utf16_offset: 0,
                },
            ))
            .unwrap();

        exec(&mut session, "fields.updateAll", json!({})).expect(
            "fields.updateAll must skip locked/revision/Forms targets and update unlocked Sec2",
        );

        let body_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        // Sec1 (Forms-protected) stayed untouched.
        assert!(body_xml.contains("Sec1StaleRef"));
        assert!(body_xml.contains("Sec1StaleToc"));
        // Sec2 locked/revision targets stayed untouched.
        assert!(body_xml.contains("LockedInlineRef"));
        assert!(body_xml.contains("RevInlineRef"));
        assert!(body_xml.contains("LockedToc"));
        assert!(body_xml.contains("RevIndex"));
        // Sec2 unlocked targets updated!
        assert!(!body_xml.contains("Sec2StaleRef"));
        assert!(body_xml.contains("Fresh Target"));
        assert!(!body_xml.contains("UnlockedToc"));
        assert!(!body_xml.contains("UnlockedIndex"));
        assert!(body_xml.contains(">21<"));
        // Header (Forms-protected) stayed untouched.
        let hdr_part = super::story_part(
            session.package(),
            &StoryScope::HeaderFooter {
                rel_id: "r3".to_owned(),
            },
        )
        .unwrap();
        let hdr_xml =
            String::from_utf8(rocx_store::serialize_ooxml_part(hdr_part).unwrap()).unwrap();
        assert!(hdr_xml.contains("HdrFormsProtected"));
    }

    #[test]
    fn cross_story_update_all_and_insert_cross_reference_commit_atomically() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{}">
                <w:body>
                    <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Unbookmarked Heading</w:t></w:r></w:p>
                    <w:p><w:bookmarkStart w:id="1" w:name="BmA"/><w:r><w:t>ValueA</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
                    <w:p><w:fldSimple w:instr=" REF BmA "><w:r><w:t>StaleBody</w:t></w:r></w:fldSimple></w:p>
                    <w:sectPr><w:headerReference w:type="default" r:id="r3"/></w:sectPr>
                </w:body>
            </w:document>"#,
            rocx_store::RELS_NS
        );
        let hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}">
                <w:p><w:fldSimple w:instr=" REF BmA "><w:r><w:t>StaleHdr</w:t></w:r></w:fldSimple></w:p>
                <w:p><w:ins w:id="7" w:author="Ed" w:date="2026-01-01T00:00:00Z"><w:r><w:t>RevHdr</w:t></w:r></w:ins></w:p>
            </w:hdr>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{}"/></Types>"#,
            rocx_store::CONTENT_TYPE_HEADER
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{}" Target="header1.xml"/></Relationships>"#,
            rocx_store::REL_TYPE_HEADER
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/header1.xml".to_owned(), hdr.as_bytes()),
        ])
        .unwrap();
        let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        let body_heading_id = session.store().body().index().paragraphs()[0];
        let hdr_scope = StoryScope::HeaderFooter {
            rel_id: "r3".to_owned(),
        };
        let (hdr_part_id, hdr_part) =
            super::story_part_and_id(session.package(), &hdr_scope).unwrap();
        let hdr_paras: Vec<_> = hdr_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == rocx_store::NodeKind::Paragraph)
            .map(|e| e.id)
            .collect();
        let hdr_editable_p = hdr_paras[0];
        let hdr_rev_p = hdr_paras[1];

        // 1. Cross-story insert.crossReference from revision-marked Header paragraph to unbookmarked Body heading:
        // must fail AND roll back Body bookmark creation atomically!
        session
            .set_selection(DocumentSelection::collapsed(
                hdr_scope.clone(),
                CaretPosition {
                    part_id: hdr_part_id.clone(),
                    paragraph_id: hdr_rev_p,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        let pkg_before_fail = session.package().clone();
        let rev_before_fail = session.store().revision();
        assert!(
            exec(
                &mut session,
                "insert.crossReference",
                json!({ "targetKind": "heading", "paragraphId": body_heading_id.0 }),
            )
            .is_err()
        );
        assert_eq!(
            session.package(),
            &pkg_before_fail,
            "failed cross-story insert.crossReference must NOT leave orphaned bookmark in Body"
        );
        assert_eq!(session.store().revision(), rev_before_fail);
        assert!(session.undo().is_none());

        // 2. Valid cross-story insert.crossReference from editable Header paragraph undoes atomically in one step.
        session
            .set_selection(DocumentSelection::collapsed(
                hdr_scope.clone(),
                CaretPosition {
                    part_id: hdr_part_id,
                    paragraph_id: hdr_editable_p,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        exec(
            &mut session,
            "insert.crossReference",
            json!({ "targetKind": "heading", "paragraphId": body_heading_id.0 }),
        )
        .expect("valid cross-story insert.crossReference");
        assert!(
            session.store().body().index().bookmarks().len() > 1,
            "Body must receive _Ref bookmark"
        );
        session.undo().expect("single atomic undo");
        assert_eq!(
            session.package(),
            &pkg_before_fail,
            "single undo must revert both Header field and Body bookmark"
        );

        // 3. Cross-story fields.updateAll updates both Body and Header and undoes atomically in one step.
        exec(&mut session, "fields.updateAll", json!({})).expect("cross-story fields.updateAll");
        let body_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        let hdr_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(
                super::story_part(session.package(), &hdr_scope).unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(!body_xml.contains("StaleBody"));
        assert!(!hdr_xml.contains("StaleHdr"));
        session.undo().expect("single atomic undo for updateAll");
        assert_eq!(session.package(), &pkg_before_fail);
        session.redo().expect("single atomic redo for updateAll");
        let hdr_xml_redo = String::from_utf8(
            rocx_store::serialize_ooxml_part(
                super::story_part(session.package(), &hdr_scope).unwrap(),
            )
            .unwrap(),
        )
        .unwrap();
        assert!(!hdr_xml_redo.contains("StaleHdr"));

        // 4. Direct multi-story failure in commit_per_story_field_ops rolls back Body completely.
        session.undo().expect("undo back to initial");
        let pkg_before_partial = session.package().clone();
        let rev_before_partial = session.store().revision();
        let body_fld_id = session.store().body().index().paragraphs()[2];
        let body_fld_node =
            rocx_store::ops::find_element_in_part(session.package().main_part(), body_fld_id)
                .unwrap()
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.kind == rocx_store::NodeKind::FldSimple)
                .unwrap()
                .id;
        let fail_err = super::commit_per_story_field_ops(
            &mut session,
            vec![
                (
                    StoryScope::Body,
                    vec![rocx_store::TreeDocOp::SetFieldResult {
                        field_start_id: body_fld_node,
                        result: "ShouldRollBack".to_owned(),
                    }],
                ),
                (
                    hdr_scope,
                    vec![rocx_store::TreeDocOp::SetFieldResult {
                        field_start_id: rocx_contracts::NodeId(999_999),
                        result: "Nope".to_owned(),
                    }],
                ),
            ],
        )
        .unwrap_err();
        assert!(matches!(
            fail_err,
            CommandError::Rejected(rocx_store::StoreRejection::NodeNotFound)
        ));
        assert_eq!(
            session.package(),
            &pkg_before_partial,
            "failed multi-story field commit must roll back Body mutation atomically"
        );
        assert_eq!(session.store().revision(), rev_before_partial);
        assert!(session.undo().is_none());
    }

    fn make_test_noisy_png(w: u32, h: u32, seed: u32) -> Vec<u8> {
        fn crc32(data: &[u8]) -> u32 {
            let mut crc = 0xFFFF_FFFF_u32;
            for &b in data {
                crc ^= u32::from(b);
                for _ in 0..8 {
                    crc = if crc & 1 != 0 {
                        (crc >> 1) ^ 0xEDB8_8320
                    } else {
                        crc >> 1
                    };
                }
            }
            !crc
        }
        fn push_chunk(out: &mut Vec<u8>, tag: &[u8; 4], data: &[u8]) {
            out.extend_from_slice(&(data.len() as u32).to_be_bytes());
            out.extend_from_slice(tag);
            out.extend_from_slice(data);
            let mut crc_in = Vec::with_capacity(4 + data.len());
            crc_in.extend_from_slice(tag);
            crc_in.extend_from_slice(data);
            out.extend_from_slice(&crc32(&crc_in).to_be_bytes());
        }
        let mut raw = Vec::with_capacity((h * (1 + w * 4)) as usize);
        for y in 0..h {
            raw.push(0);
            for x in 0..w {
                let r = ((x.wrapping_mul(37 + seed) ^ y.wrapping_mul(73)) & 0xFF) as u8;
                let g = ((x.wrapping_mul(19) + y.wrapping_mul(59 + seed)) & 0xFF) as u8;
                raw.extend_from_slice(&[r, g, r ^ g, 255]);
            }
        }
        let mut zlib = vec![0x78, 0x01];
        let chunks: Vec<&[u8]> = raw.chunks(65_535).collect();
        for (idx, ch) in chunks.iter().enumerate() {
            zlib.push(u8::from(idx + 1 == chunks.len()));
            let len = ch.len() as u16;
            zlib.extend_from_slice(&len.to_le_bytes());
            zlib.extend_from_slice(&(!len).to_le_bytes());
            zlib.extend_from_slice(ch);
        }
        let (mut s1, mut s2) = (1_u32, 0_u32);
        for &b in &raw {
            s1 = (s1 + u32::from(b)) % 65_521;
            s2 = (s2 + s1) % 65_521;
        }
        zlib.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());

        let mut out = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        push_chunk(&mut out, b"IHDR", &ihdr);
        push_chunk(&mut out, b"IDAT", &zlib);
        push_chunk(&mut out, b"IEND", &[]);
        out
    }

    fn find_layout_drawing_effects(
        layout: &rocx_layout::DocumentLayout,
        drawing_id: u64,
    ) -> Option<rocx_contracts::ImageEffectsSpec> {
        use rocx_layout::{BlockBox, InlineSpacerKind};

        for page in layout.pages.iter() {
            for col in page.columns.iter() {
                for block in col.blocks.iter() {
                    if let BlockBox::Paragraph(p) = block {
                        for line in p.lines.iter() {
                            for sp in line.spacers.iter() {
                                if let InlineSpacerKind::InlineDrawing(Some(db)) = &sp.kind
                                    && db.node_id.0 == drawing_id
                                {
                                    return db.image_effects.as_deref().copied();
                                }
                            }
                        }
                    }
                }
            }
        }
        None
    }

    fn verify_effects_round_trip(session: &mut EditorSession, d1: u64) {
        use rocx_contracts::ImageColorMode;

        exec(
            session,
            "image.effects",
            json!({
                "drawingId": d1,
                "colorMode": "sepia",
                "brightness": 15,
                "contrast": -10,
                "saturation": 25,
                "gamma": 1.5,
                "redOffset": 10,
                "greenOffset": -5,
                "blueOffset": 0,
            }),
        )
        .expect("image.effects");
        let layout = session.ensure_layout().expect("layout after effects");
        let fx = find_layout_drawing_effects(layout, d1).expect("DrawingBox::image_effects Some");
        assert_eq!(fx.color_mode, ImageColorMode::Sepia);
        assert_eq!(fx.brightness, 15);
        assert_eq!(fx.contrast, -10);
        assert_eq!(fx.saturation, 25);
        assert!((fx.gamma - 1.5).abs() < 1e-5);
        assert_eq!(fx.red_offset, 10);
        assert_eq!(fx.green_offset, -5);

        exec(
            session,
            "image.effects",
            json!({ "drawingId": d1, "reset": true }),
        )
        .expect("reset image.effects");
        let layout_reset = session.ensure_layout().expect("layout after reset");
        assert!(find_layout_drawing_effects(layout_reset, d1).is_none());
    }

    #[test]
    fn image_effects_and_compress_commands_round_trip_and_skip_svg() {
        use base64::Engine as _;

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let png1 = make_test_noisy_png(240, 240, 1);
        let png2 = make_test_noisy_png(240, 240, 7);
        let svg_bytes =
            br#"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="40"><rect width="40" height="40" fill="blue"/></svg>"#;

        let insert_img = |s: &mut EditorSession, bytes: &[u8], ct: &str| {
            exec(
                s,
                "image.insert",
                json!({
                    "bytesBase64": base64::engine::general_purpose::STANDARD.encode(bytes),
                    "contentType": ct,
                    "widthEmu": 914_400,
                    "heightEmu": 914_400,
                }),
            )
            .unwrap()
            .data["drawingId"]
                .as_u64()
                .unwrap()
        };
        let d1 = insert_img(&mut session, &png1, "image/png");
        let _d2 = insert_img(&mut session, &png2, "image/png");
        let d_svg = insert_img(&mut session, svg_bytes, "image/svg+xml");

        verify_effects_round_trip(&mut session, d1);

        let svg_out = exec(
            &mut session,
            "image.compress",
            json!({ "drawingId": d_svg, "preset": "email96" }),
        )
        .expect("skip svg compress");
        assert!(!svg_out.changed);
        assert_eq!(svg_out.data["compressedCount"].as_u64(), Some(0));
        assert_eq!(svg_out.data["skippedSvgCount"].as_u64(), Some(1));

        let pkg_before_compress = session.package().clone();
        let comp_out = exec(
            &mut session,
            "image.compress",
            json!({
                "drawingId": d1,
                "preset": "email96",
                "jpegQuality": 75,
                "format": "jpeg",
                "deleteCroppedAreas": true,
                "applyToAll": true,
            }),
        )
        .expect("compress all");
        assert!(comp_out.changed);
        assert_eq!(comp_out.data["compressedCount"].as_u64(), Some(2));
        assert_eq!(comp_out.data["skippedSvgCount"].as_u64(), Some(1));
        assert!(comp_out.data["savedBytes"].as_u64().unwrap() > 0);
        assert_ne!(session.package(), &pkg_before_compress);

        session.undo().expect("atomic undo of multi-image compress");
        assert_eq!(session.package(), &pkg_before_compress);
    }

    #[test]
    fn image_insert_and_compress_jxl_with_selectable_rates_and_undo() {
        use base64::Engine as _;
        use rocx_contracts::{ImageCompressionFormat, ImageCompressionPreset};

        use crate::{ImageCompressPlanOptions, preview_image_compression};

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let png_src = make_test_noisy_png(256, 256, 13);

        // Insert a real JXL image (compressed from PNG) and confirm image.insert probes it cleanly.
        let jxl_seed = rocx_paint_ir::compress_raster_image(
            &png_src,
            &rocx_paint_ir::ImageCompressionOptions {
                target_ppi: None,
                format: ImageCompressionFormat::Jxl,
                jxl_quality: Some(80),
                ..rocx_paint_ir::ImageCompressionOptions::default()
            },
        )
        .expect("encode seed jxl");
        let jxl_insert = exec(
            &mut session,
            "image.insert",
            json!({
                "bytesBase64": base64::engine::general_purpose::STANDARD.encode(&jxl_seed.bytes),
                "contentType": "image/jxl",
            }),
        )
        .expect("insert jxl image without explicit emu");
        assert!(jxl_insert.changed);
        assert!(
            session
                .package()
                .raw_parts()
                .keys()
                .any(|id| id.as_str().ends_with(".jxl"))
        );

        // Compress a PNG drawing to JXL with selectable compression rates.
        let mut s_rates = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let d_png = exec(
            &mut s_rates,
            "image.insert",
            json!({
                "bytesBase64": base64::engine::general_purpose::STANDARD.encode(&png_src),
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400,
            }),
        )
        .expect("insert png")
        .data["drawingId"]
            .as_u64()
            .unwrap();

        let preview_compact = preview_image_compression(
            &s_rates,
            ImageCompressPlanOptions {
                preset: ImageCompressionPreset::Print220,
                custom_ppi: None,
                jpeg_quality: 85,
                jxl_quality: Some(45),
                format: ImageCompressionFormat::Jxl,
                delete_cropped_areas: false,
                apply_to_all: true,
            },
        )
        .expect("preview jxl 45");
        let preview_high = preview_image_compression(
            &s_rates,
            ImageCompressPlanOptions {
                preset: ImageCompressionPreset::Print220,
                custom_ppi: None,
                jpeg_quality: 85,
                jxl_quality: Some(90),
                format: ImageCompressionFormat::Jxl,
                delete_cropped_areas: false,
                apply_to_all: true,
            },
        )
        .expect("preview jxl 90");
        assert_eq!(preview_compact.target_count, 1);
        assert_eq!(preview_high.target_count, 1);
        assert!(
            preview_compact.compressed_bytes < preview_high.compressed_bytes,
            "compact JXL ({}) should be smaller than high-quality JXL ({})",
            preview_compact.compressed_bytes,
            preview_high.compressed_bytes
        );

        // Conflicting jxlLossless + jxlQuality < 100 must be rejected.
        assert!(
            exec(
                &mut s_rates,
                "image.compress",
                json!({
                    "drawingId": d_png,
                    "format": "jxl",
                    "jxlLossless": true,
                    "jxlQuality": 70,
                }),
            )
            .is_err()
        );

        // Execute JXL compression at rate 55 and verify parity with preview + undo.
        let pkg_before = s_rates.package().clone();
        let comp = exec(
            &mut s_rates,
            "image.compress",
            json!({
                "drawingId": d_png,
                "preset": "print220",
                "format": "jxl",
                "jxlQuality": 55,
            }),
        )
        .expect("compress png to jxl");
        assert!(comp.changed);
        assert_eq!(comp.data["compressedCount"].as_u64(), Some(1));
        let jxl_part = s_rates
            .package()
            .raw_parts()
            .keys()
            .find(|id| id.as_str().ends_with(".jxl"))
            .cloned()
            .expect("compressed .jxl media part");
        assert_eq!(
            s_rates.package().content_types().resolve(jxl_part.as_str()),
            Some("image/jxl")
        );

        s_rates.undo().expect("undo jxl compression");
        assert_eq!(s_rates.package(), &pkg_before);

        // Lossless JXL mode (jxlLossless: true) is accepted cleanly.
        let lossless = exec(
            &mut s_rates,
            "image.compress",
            json!({
                "drawingId": d_png,
                "preset": "print220",
                "format": "jxl",
                "jxlLossless": true,
            }),
        )
        .expect("lossless jxl compress command executes cleanly");
        assert!(lossless.data["compressedCount"].as_u64().is_some());
    }

    fn test_drawing_xml(id: u32, rid: &str) -> String {
        format!(
            r#"<w:drawing xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:pic="http://schemas.openxmlformats.org/drawingml/2006/picture"><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="{id}" name="Pic{id}"/><a:graphic><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic><pic:nvPicPr><pic:cNvPr id="{id}" name="Pic{id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rid}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="914400" cy="914400"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing>"#
        )
    }

    fn verify_sdt_and_tracked_skip(png_big: &[u8]) {
        use rocx_contracts::{
            ImageCompressionFormat, ImageCompressionPreset, PartId, ResourceLimits,
        };
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES,
            OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_IMAGE,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, WML_NS, XmlNamespace,
            write_zip_deterministic,
        };

        use crate::{ImageCompressPlanOptions, preview_image_compression};

        let r_ns = XmlNamespace::Rels.as_str();
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdImg1" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/><Relationship Id="rIdImg2" Type="{REL_TYPE_IMAGE}" Target="media/img2.png"/><Relationship Id="rIdImg3" Type="{REL_TYPE_IMAGE}" Target="media/img3.png"/></Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:sdt><w:sdtPr><w:lock w:val="sdtContentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r>{}</w:r></w:p></w:sdtContent></w:sdt>
                <w:p><w:ins w:id="1" w:author="A" w:date="2026-01-01T00:00:00Z"><w:r>{}</w:r></w:ins></w:p>
                <w:sectPr/>
            </w:body></w:document>"#,
            test_drawing_xml(1, "rIdImg1"),
            test_drawing_xml(2, "rIdImg2"),
            test_drawing_xml(3, "rIdImg3"),
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/media/img1.png".to_owned(), png_big),
            ("word/media/img2.png".to_owned(), png_big),
            ("word/media/img3.png".to_owned(), png_big),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        let opts_all = ImageCompressPlanOptions {
            preset: ImageCompressionPreset::Email96,
            custom_ppi: None,
            jpeg_quality: 75,
            jxl_quality: None,
            format: ImageCompressionFormat::Jpeg,
            delete_cropped_areas: false,
            apply_to_all: true,
        };
        assert_eq!(
            preview_image_compression(&session, opts_all)
                .unwrap()
                .target_count,
            1
        );

        let out = exec(
            &mut session,
            "image.compress",
            json!({ "preset": "email96", "jpegQuality": 75, "format": "jpeg", "applyToAll": true }),
        )
        .expect("applyToAll compresses only editable image");
        assert!(out.changed);
        assert_eq!(out.data["compressedCount"].as_u64(), Some(1));
        assert_eq!(
            session
                .package()
                .raw_part(&PartId::new("word/media/img2.png").unwrap()),
            Some(png_big)
        );
        assert_eq!(
            session
                .package()
                .raw_part(&PartId::new("word/media/img3.png").unwrap()),
            Some(png_big)
        );
    }

    fn verify_forms_protection_skip(png_big: &[u8]) {
        use rocx_contracts::{
            ImageCompressionFormat, ImageCompressionPreset, PartId, ResourceLimits,
        };
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS,
            CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
            OoxmlPackage, REL_TYPE_HEADER, REL_TYPE_IMAGE, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, XmlNamespace, write_zip_deterministic,
        };

        use crate::{ImageCompressPlanOptions, preview_image_compression};

        let r_ns = XmlNamespace::Rels.as_str();
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="png" ContentType="image/png"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rIdImg1" Type="{REL_TYPE_IMAGE}" Target="media/img1.png"/><Relationship Id="rIdImg2" Type="{REL_TYPE_IMAGE}" Target="media/img2.png"/></Relationships>"#
        );
        let hdr_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdHImg" Type="{REL_TYPE_IMAGE}" Target="media/hdr.png"/></Relationships>"#
        );
        let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:body>
                <w:p><w:r>{}</w:r></w:p>
                <w:p><w:pPr><w:sectPr/></w:pPr></w:p>
                <w:p><w:r>{}</w:r></w:p>
                <w:sectPr><w:formProt w:val="0"/><w:headerReference w:type="default" r:id="rIdHdr"/></w:sectPr>
            </w:body></w:document>"#,
            test_drawing_xml(1, "rIdImg1"),
            test_drawing_xml(2, "rIdImg2"),
        );
        let hdr = format!(
            r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{r_ns}"><w:p><w:r>{}</w:r></w:p></w:hdr>"#,
            test_drawing_xml(3, "rIdHImg"),
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            (
                "word/_rels/header1.xml.rels".to_owned(),
                hdr_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/header1.xml".to_owned(), hdr.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/media/img1.png".to_owned(), png_big),
            ("word/media/img2.png".to_owned(), png_big),
            ("word/media/hdr.png".to_owned(), png_big),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        let opts_all = ImageCompressPlanOptions {
            preset: ImageCompressionPreset::Email96,
            custom_ppi: None,
            jpeg_quality: 75,
            jxl_quality: None,
            format: ImageCompressionFormat::Jpeg,
            delete_cropped_areas: false,
            apply_to_all: true,
        };
        assert_eq!(
            preview_image_compression(&session, opts_all)
                .unwrap()
                .target_count,
            1
        );

        let out = exec(
            &mut session,
            "image.compress",
            json!({ "preset": "email96", "jpegQuality": 75, "format": "jpeg", "applyToAll": true }),
        )
        .expect("forms applyToAll compresses only open section");
        assert!(out.changed);
        assert_eq!(out.data["compressedCount"].as_u64(), Some(1));
        assert_eq!(
            session
                .package()
                .raw_part(&PartId::new("word/media/img1.png").unwrap()),
            Some(png_big)
        );
        assert_eq!(
            session
                .package()
                .raw_part(&PartId::new("word/media/hdr.png").unwrap()),
            Some(png_big)
        );
    }

    #[test]
    fn compress_apply_to_all_and_preview_skip_locked_tracked_and_forms_protected_drawings() {
        let png_big = make_test_noisy_png(240, 240, 11);
        verify_sdt_and_tracked_skip(&png_big);
        verify_forms_protection_skip(&png_big);
    }

    #[test]
    fn shape_and_linked_textbox_commands_round_trip() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

        let shp_out = exec(
            &mut session,
            "insert.shape",
            json!({
                "preset": "star5",
                "widthEmu": 1_828_800,
                "heightEmu": 914_400,
                "fillHex": "336699",
                "strokeHex": "112233",
                "strokeWidthEmu": 12_700,
                "strokeDash": "dash",
            }),
        )
        .expect("insert.shape");
        let shape_id = shp_out.data["drawingId"].as_u64().expect("shape id");

        exec(
            &mut session,
            "shape.style",
            json!({
                "drawingId": shape_id,
                "preset": "heart",
                "fillHex": "FF5500",
                "strokeDash": "dashDot",
                "verticalAnchor": "ctr",
            }),
        )
        .expect("shape.style");
        let insp0 = exec(
            &mut session,
            "shape.inspect",
            json!({ "drawingId": shape_id }),
        )
        .expect("shape.inspect");
        assert_eq!(insp0.data["preset"].as_str(), Some("heart"));
        assert_eq!(insp0.data["fillHex"].as_str(), Some("FF5500"));
        assert_eq!(insp0.data["strokeDash"].as_str(), Some("dashDot"));

        let tb1_out = exec(
            &mut session,
            "insert.textBox",
            json!({
                "widthEmu": 1_828_800,
                "heightEmu": 457_200,
                "text": "Initial box text",
            }),
        )
        .expect("insert.textBox 1");
        let tb1_id = tb1_out.data["drawingId"].as_u64().expect("tb1 id");

        let tb2_out = exec(
            &mut session,
            "insert.textBox",
            json!({
                "widthEmu": 1_143_000,
                "heightEmu": 1_828_800,
            }),
        )
        .expect("insert.textBox 2");
        let tb2_id = tb2_out.data["drawingId"].as_u64().expect("tb2 id");

        exec(
            &mut session,
            "shape.setText",
            json!({
                "drawingId": tb1_id,
                "text": "One two three four five six seven eight nine ten eleven twelve thirteen fourteen fifteen",
            }),
        )
        .expect("shape.setText");

        let link_out = exec(
            &mut session,
            "shape.linkTextBox",
            json!({
                "sourceDrawingId": tb1_id,
                "targetDrawingId": tb2_id,
            }),
        )
        .expect("shape.linkTextBox");
        assert!(link_out.changed);

        let insp1 = exec(
            &mut session,
            "shape.inspect",
            json!({ "drawingId": tb1_id }),
        )
        .expect("inspect tb1");
        let insp2 = exec(
            &mut session,
            "shape.inspect",
            json!({ "drawingId": tb2_id }),
        )
        .expect("inspect tb2");
        assert!(insp1.data["linkedTxbxId"].as_u64().is_some());
        assert_eq!(insp1.data["linkedTxbxSeq"].as_u64(), Some(0));
        assert_eq!(insp2.data["linkedTxbxId"], insp1.data["linkedTxbxId"]);
        assert_eq!(insp2.data["linkedTxbxSeq"].as_u64(), Some(1));

        exec(
            &mut session,
            "shape.unlinkTextBox",
            json!({ "drawingId": tb2_id }),
        )
        .expect("shape.unlinkTextBox");
        let insp2_after = exec(
            &mut session,
            "shape.inspect",
            json!({ "drawingId": tb2_id }),
        )
        .expect("inspect tb2 after unlink");
        assert!(insp2_after.data["linkedTxbxId"].is_null());

        session.undo().expect("undo unlink");
        let insp2_undo = exec(
            &mut session,
            "shape.inspect",
            json!({ "drawingId": tb2_id }),
        )
        .expect("inspect tb2 after undo");
        assert_eq!(insp2_undo.data["linkedTxbxSeq"].as_u64(), Some(1));
    }

    #[test]
    fn smartart_commands_and_dialog_tree_ops_round_trip() {
        use crate::slots::{CLASSIC_MENUS, RIBBON_TABS, execute_slot};

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

        // Insert -> Illustrations Ribbon group and Classic Insert menu expose insert.smartArt.
        let insert_tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == "insert")
            .expect("insert tab");
        let illustrations = insert_tab
            .groups
            .iter()
            .find(|g| g.id == "insert.illustrations")
            .expect("insert.illustrations");
        assert!(illustrations.slots.contains(&"insert.smartArt"));
        let insert_menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "insert")
            .expect("classic insert menu");
        assert!(
            insert_menu
                .items
                .iter()
                .any(|item| matches!(item, crate::slots::ClassicMenuItem::Slot("insert.smartArt")))
        );

        let inserted = execute_slot(
            &mut session,
            "insert.smartArt",
            Some(json!({
                "layout": "basicProcess",
                "palette": "accent2",
                "nodes": [
                    { "id": "n1", "label": "Draft", "children": [] },
                    { "id": "n2", "label": "Review", "children": [] }
                ]
            })),
        )
        .expect("insert.smartArt");
        let did = inserted.data["drawingId"].as_u64().expect("drawingId");
        assert_eq!(inserted.data["layout"].as_str(), Some("basicProcess"));
        assert_eq!(inserted.data["palette"].as_str(), Some("accent2"));

        let updated = exec(
            &mut session,
            "smartArt.update",
            json!({
                "drawingId": did,
                "layout": "hierarchy",
                "palette": "colorful",
                "nodes": [
                    {
                        "id": "root",
                        "label": "Director",
                        "children": [
                            { "id": "c1", "label": "Team A", "children": [] }
                        ]
                    }
                ]
            }),
        )
        .expect("smartArt.update");
        assert_eq!(updated.data["layout"].as_str(), Some("hierarchy"));

        let inspected = exec(
            &mut session,
            "smartArt.inspect",
            json!({ "drawingId": did }),
        )
        .expect("smartArt.inspect");
        assert!(!inspected.changed);
        assert_eq!(inspected.data["palette"].as_str(), Some("colorful"));
        assert_eq!(
            inspected.data["nodes"][0]["children"][0]["label"].as_str(),
            Some("Team A")
        );

        let org_updated = exec(
            &mut session,
            "smartArt.update",
            json!({
                "drawingId": did,
                "layout": "orgChart",
                "nodes": [
                    {
                        "id": "ceo",
                        "label": "CEO",
                        "children": [
                            { "id": "ea", "label": "Advisor", "role": "assistant", "children": [] },
                            { "id": "vp", "label": "VP", "role": "subordinate", "children": [] }
                        ]
                    }
                ]
            }),
        )
        .expect("smartArt.update orgChart");
        assert_eq!(org_updated.data["layout"].as_str(), Some("orgChart"));
        assert_eq!(
            org_updated.data["nodes"][0]["children"][0]["role"].as_str(),
            Some("assistant")
        );
        assert!(org_updated.data["nodes"][0]["children"][1].get("role").is_none());

        for layout_id in [
            "radialVenn",
            "chevronProcess",
            "pictureAccentList",
            "verticalTimeline",
        ] {
            let res = exec(
                &mut session,
                "smartArt.update",
                json!({ "drawingId": did, "layout": layout_id }),
            )
            .expect("update new layout");
            assert_eq!(res.data["layout"].as_str(), Some(layout_id));
        }
    }

    #[test]
    fn latex_omml_layout_and_equation_commands_round_trip() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

        let inserted = exec(
            &mut session,
            "insert.equation",
            json!({
                "latex": r"\binom{n}{k} + \begin{cases} x & x \geq 0 \\ -x & x < 0 \end{cases}",
                "display": true
            }),
        )
        .expect("insert.equation with latex");
        assert!(inserted.changed);
        let eq_id = inserted.data["equationId"].as_u64().expect("equationId");

        // Layout the document containing \binom and cases cleanly.
        let reg = std::sync::Arc::new(rocx_fonts::FontRegistry::new(
            rocx_fonts::DiscoveryMode::BundledOnly,
        ));
        let measurer = rocx_fonts::ShapedTextMeasurer::new(reg);
        let laid = rocx_layout::layout_document_full(
            session.package(),
            &measurer,
            None,
            &rocx_layout::LayoutOptions::default(),
        )
        .expect("layout document with latex equation");
        assert!(!laid.pages.is_empty());

        let inspected = exec(
            &mut session,
            "equation.inspect",
            json!({ "equationId": eq_id }),
        )
        .expect("equation.inspect");
        assert!(!inspected.changed);
        assert_eq!(inspected.data["equationId"].as_u64(), Some(eq_id));
        assert_eq!(inspected.data["display"].as_bool(), Some(true));
        let latex = inspected.data["latex"].as_str().expect("latex string");
        assert!(latex.contains(r"\binom{n}{k}"), "latex was `{latex}`");
        assert!(latex.contains(r"\begin{cases}"), "latex was `{latex}`");
        let omml_xml = inspected.data["ommlXml"].as_str().expect("ommlXml");
        assert!(omml_xml.contains("<m:oMathPara"));

        let updated = exec(
            &mut session,
            "equation.update",
            json!({
                "equationId": eq_id,
                "latex": r"\frac{a}{b}",
                "display": false
            }),
        )
        .expect("equation.update");
        assert!(updated.changed);
        assert_eq!(updated.data["equationId"].as_u64(), Some(eq_id));
        assert_eq!(updated.data["display"].as_bool(), Some(false));
        assert_eq!(updated.data["latex"].as_str(), Some(r"\frac{a}{b}"));

        let inspected_after = exec(
            &mut session,
            "equation.inspect",
            json!({ "equationId": eq_id }),
        )
        .expect("equation.inspect after update");
        assert_eq!(inspected_after.data["display"].as_bool(), Some(false));
        assert_eq!(inspected_after.data["latex"].as_str(), Some(r"\frac{a}{b}"));

        // Undo restores the original display equation atomically.
        exec(&mut session, "edit.undo", json!({})).expect("undo equation.update");
        let after_undo = exec(
            &mut session,
            "equation.inspect",
            json!({ "equationId": eq_id }),
        )
        .expect("equation.inspect after undo");
        assert_eq!(after_undo.data["display"].as_bool(), Some(true));
        assert!(
            after_undo.data["latex"]
                .as_str()
                .is_some_and(|s| s.contains(r"\binom{n}{k}"))
        );

        // Selection fallback when equationId omitted, plus linearText update & validation gates.
        let inferred_inspect = exec(&mut session, "equation.inspect", json!({}))
            .expect("equation.inspect selection fallback");
        assert_eq!(inferred_inspect.data["equationId"].as_u64(), Some(eq_id));

        let lin_updated = exec(
            &mut session,
            "equation.update",
            json!({ "linearText": "E=mc^2" }),
        )
        .expect("equation.update linearText");
        assert_eq!(lin_updated.data["display"].as_bool(), Some(false));
        assert_eq!(lin_updated.data["latex"].as_str(), Some("E=mc^2"));

        assert!(
            exec(
                &mut session,
                "insert.equation",
                json!({ "latex": "x", "linearText": "x" }),
            )
            .is_err()
        );
        assert!(
            exec(
                &mut session,
                "equation.update",
                json!({ "equationId": eq_id, "latex": r"\begin{matrix} unclosed" }),
            )
            .is_err()
        );
        let p0_id = session.store().body().index().paragraphs()[0].0;
        assert!(
            exec(
                &mut session,
                "equation.inspect",
                json!({ "equationId": p0_id }),
            )
            .is_err()
        );
    }

    #[test]
    fn equation_update_inner_omath_promotion_resolves_surviving_id() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();

        let inserted = exec(
            &mut session,
            "insert.equation",
            json!({ "latex": "x", "display": true }),
        )
        .expect("insert display equation");
        let para_eq_id = inserted.data["equationId"]
            .as_u64()
            .expect("para equationId");

        let para_el =
            super::find_element_in_part(session.package().main_part(), super::NodeId(para_eq_id))
                .expect("oMathPara element");
        assert_eq!(para_el.local_name.as_ref(), "oMathPara");
        let inner_id = para_el
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.local_name.as_ref() == "oMath")
            .expect("inner oMath child")
            .id
            .0;

        let updated = exec(
            &mut session,
            "equation.update",
            json!({
                "equationId": inner_id,
                "latex": r"\frac{1}{2}",
                "display": true
            }),
        )
        .expect("equation.update promoting sole inner oMath");
        assert!(updated.changed);
        assert_eq!(updated.data["equationId"].as_u64(), Some(para_eq_id));
        assert_eq!(updated.data["display"].as_bool(), Some(true));
        assert_eq!(updated.data["latex"].as_str(), Some(r"\frac{1}{2}"));

        let inspected = exec(
            &mut session,
            "equation.inspect",
            json!({ "equationId": para_eq_id }),
        )
        .expect("equation.inspect surviving oMathPara");
        assert_eq!(inspected.data["equationId"].as_u64(), Some(para_eq_id));
        assert_eq!(inspected.data["display"].as_bool(), Some(true));
        assert_eq!(inspected.data["latex"].as_str(), Some(r"\frac{1}{2}"));

        assert!(
            exec(
                &mut session,
                "equation.inspect",
                json!({ "equationId": inner_id }),
            )
            .is_err()
        );
    }

    #[test]
    fn linear_text_equation_commands_preserve_display_placement() {
        let mut session = blank_session();
        let inserted = exec(
            &mut session,
            "insert.equation",
            json!({ "linearText": "E = mc^2", "display": true }),
        )
        .expect("insert linear display equation");
        let eq_id = inserted.data["equationId"].as_u64().expect("equationId");

        let insp = exec(
            &mut session,
            "equation.inspect",
            json!({ "equationId": eq_id }),
        )
        .expect("inspect linear display equation");
        assert_eq!(insp.data["display"].as_bool(), Some(true));

        let updated = exec(
            &mut session,
            "equation.update",
            json!({ "equationId": eq_id, "linearText": "x + y = z", "display": false }),
        )
        .expect("update linear inline equation");
        assert_eq!(updated.data["display"].as_bool(), Some(false));

        let promoted = exec(
            &mut session,
            "equation.update",
            json!({ "equationId": eq_id, "linearText": "a^2 + b^2 = c^2", "display": true }),
        )
        .expect("promote linear equation back to display");
        assert_eq!(promoted.data["display"].as_bool(), Some(true));
    }

    #[test]
    fn barcode_svg_parses_offline_and_commands_round_trip() {
        use crate::slots::{CLASSIC_MENUS, RIBBON_TABS, execute_slot, selected_drawing_is_barcode};
        use rocx_paint_ir::images::translate_svg_to_commands;

        let mut session = blank_session();

        // Insert -> Illustrations Ribbon group and Classic Insert menu expose insert.barcode.
        let insert_tab = RIBBON_TABS
            .iter()
            .find(|t| t.id == "insert")
            .expect("insert tab");
        let illustrations = insert_tab
            .groups
            .iter()
            .find(|g| g.id == "insert.illustrations")
            .expect("insert.illustrations");
        assert!(illustrations.slots.contains(&"insert.barcode"));
        let insert_menu = CLASSIC_MENUS
            .iter()
            .find(|m| m.id == "insert")
            .expect("classic insert menu");
        assert!(
            insert_menu
                .items
                .iter()
                .any(|item| matches!(item, crate::slots::ClassicMenuItem::Slot("insert.barcode")))
        );

        let inserted = execute_slot(
            &mut session,
            "insert.barcode",
            Some(json!({
                "symbology": "qrCode",
                "payload": "HELLO",
                "ecLevel": "M",
                "fgHex": "112233",
                "bgHex": "FFFFFF",
                "showHumanText": false,
                "widthEmu": 1_828_800,
                "heightEmu": 1_828_800,
            })),
        )
        .expect("insert.barcode");
        assert!(inserted.changed);
        let did = inserted.data["drawingId"].as_u64().expect("drawingId");
        assert_eq!(inserted.data["symbology"].as_str(), Some("qrCode"));
        assert_eq!(inserted.data["payload"].as_str(), Some("HELLO"));
        assert!(selected_drawing_is_barcode(&session));

        let inspected = exec(&mut session, "barcode.inspect", json!({ "drawingId": did }))
            .expect("barcode.inspect");
        assert!(!inspected.changed);
        assert_eq!(inspected.data["ecLevel"].as_str(), Some("M"));
        assert_eq!(inspected.data["fgHex"].as_str(), Some("112233"));

        // Embedded SVG part parses cleanly offline via translate_svg_to_commands.
        let media1 = rocx_contracts::PartId::new("word/media/image1.svg").unwrap();
        let svg_bytes = session
            .package()
            .raw_part(&media1)
            .expect("embedded barcode SVG");
        let cmds = translate_svg_to_commands(
            svg_bytes,
            kurbo::Rect::new(0.0, 0.0, 144.0, 144.0),
            0.0,
            false,
            false,
        )
        .expect("translate embedded barcode SVG");
        assert!(!cmds.is_empty());

        let updated = exec(
            &mut session,
            "barcode.update",
            json!({
                "drawingId": did,
                "symbology": "ean13",
                "payload": "4006381333931",
                "bgHex": null,
                "showHumanText": true,
                "widthEmu": 2_743_200,
                "heightEmu": 914_400,
            }),
        )
        .expect("barcode.update");
        assert!(updated.changed);
        assert_eq!(updated.data["symbology"].as_str(), Some("ean13"));
        assert_eq!(updated.data["payload"].as_str(), Some("4006381333931"));
        assert!(updated.data["bgHex"].is_null());
        assert_eq!(updated.data["showHumanText"].as_bool(), Some(true));

        // Undo/redo round-trip.
        exec(&mut session, "edit.undo", json!({})).expect("undo barcode.update");
        let after_undo = exec(&mut session, "barcode.inspect", json!({})).expect("inspect undo");
        assert_eq!(after_undo.data["symbology"].as_str(), Some("qrCode"));
        assert_eq!(after_undo.data["payload"].as_str(), Some("HELLO"));
        exec(&mut session, "edit.redo", json!({})).expect("redo barcode.update");
        let after_redo = exec(&mut session, "barcode.inspect", json!({})).expect("inspect redo");
        assert_eq!(after_redo.data["symbology"].as_str(), Some("ean13"));
    }

    #[test]
    fn table_row_col_cell_and_distribute_commands_roundtrip() {
        use rocx_contracts::NodeId;
        use rocx_store::{NodeKind, ops::find_element_in_part};

        let mut s = EditorSession::new_blank(crate::SessionConfig::default()).unwrap();
        let ins = exec(&mut s, "table.insert", json!({ "rows": 2, "cols": 2 })).unwrap();
        let tbl_id = NodeId(ins.data["tableId"].as_u64().unwrap());
        let tbl = find_element_in_part(s.package().main_part(), tbl_id)
            .unwrap()
            .clone();
        let rows: Vec<_> = tbl
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == NodeKind::TableRow)
            .collect();
        let row0 = rows[0].id;
        let cell0 = rows[0]
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == NodeKind::TableCell)
            .unwrap()
            .id;

        exec(
            &mut s,
            "table.advancedProperties",
            json!({
                "tableId": tbl_id.0,
                "autoFit": false,
                "indentTwips": 180,
                "look": { "firstRow": true, "noVBand": true },
                "caption": "Sales"
            }),
        )
        .unwrap();

        exec(
            &mut s,
            "table.rowProperties",
            json!({
                "rowIds": [row0.0],
                "heightPt": 24.0,
                "rule": "exact",
                "cantSplit": true,
                "isHeader": true,
                "rowAlignment": "center",
                "hAlign": "right",
                "vAlign": "bottom"
            }),
        )
        .unwrap();

        exec(
            &mut s,
            "table.columnProperties",
            json!({
                "tableId": tbl_id.0,
                "colIndex": 0,
                "widthVal": 3200,
                "widthUnit": "dxa",
                "hAlign": "center",
                "vAlign": "center"
            }),
        )
        .unwrap();

        exec(
            &mut s,
            "table.cellProperties",
            json!({
                "cellIds": [cell0.0],
                "widthVal": 2500,
                "widthUnit": "pct",
                "margins": { "top": 60, "left": 100 },
                "wrapText": false,
                "hAlign": "both",
                "vAlign": "top"
            }),
        )
        .unwrap();

        exec(
            &mut s,
            "table.cellAlign",
            json!({ "cellIds": [cell0.0], "align": "center", "hAlign": "left" }),
        )
        .unwrap();

        let dist_c = exec(
            &mut s,
            "table.distributeColumns",
            json!({ "tableId": tbl_id.0 }),
        )
        .unwrap();
        assert_eq!(dist_c.data["widthsTwips"].as_array().unwrap().len(), 2);

        let dist_r = exec(
            &mut s,
            "table.distributeRows",
            json!({ "tableId": tbl_id.0 }),
        )
        .unwrap();
        assert_eq!(dist_r.data["rowCount"].as_u64(), Some(2));

        // Reject invalid payloads cleanly.
        assert!(
            exec(
                &mut s,
                "table.cellAlign",
                json!({ "cellIds": [cell0.0], "hAlign": "bad" })
            )
            .is_err()
        );
        assert!(
            exec(
                &mut s,
                "table.columnProperties",
                json!({ "tableId": tbl_id.0, "colIndex": 9 })
            )
            .is_err()
        );
        assert!(
            exec(
                &mut s,
                "table.advancedProperties",
                json!({ "tableId": tbl_id.0 })
            )
            .is_err()
        );
    }

    fn count_dark_pixels_in_tile(tile: &rocx_render::RgbaTile) -> usize {
        tile.pixels
            .as_chunks::<4>()
            .0
            .iter()
            .filter(|px| px[3] > 200 && px[0] < 80 && px[1] < 80 && px[2] < 80)
            .count()
    }

    #[test]
    fn issue14_barcode_renders_non_empty_pixels_on_blank_and_sandboxed_sessions() {
        use rocx_contracts::PartId;
        use rocx_layout::MediaProbeMap;
        use rocx_paint_ir::{PaintOptions, PredecodedMediaCache, paint_single_page_layout};
        use rocx_render::{FontRegistryGlyphProvider, TileRequest, rasterize_page_tile};
        use std::collections::BTreeMap;
        use std::sync::Arc;

        for sandboxed in [false, true] {
            let mut session = blank_session();
            if sandboxed {
                session.install_sandboxed_media_and_fonts(
                    Arc::new(PredecodedMediaCache::new()),
                    Arc::new(MediaProbeMap::new()),
                    &BTreeMap::new(),
                );
            }

            let ins = exec(
                &mut session,
                "insert.barcode",
                json!({
                    "symbology": "qrCode",
                    "payload": "https://rocx.example/qr",
                    "ecLevel": "M",
                    "fgHex": "000000",
                    "bgHex": "FFFFFF",
                    "showHumanText": false,
                    "widthEmu": 1_828_800,
                    "heightEmu": 1_828_800,
                }),
            )
            .expect("insert qrCode");
            let did = ins.data["drawingId"].as_u64().expect("drawingId");

            let layout = session.ensure_layout().expect("layout").clone();
            let mut opts = PaintOptions::default();
            session.apply_sandbox_media_to_paint_options(&mut opts);
            let list =
                paint_single_page_layout(&layout, 0, session.package(), session.fonts(), &opts)
                    .expect("paint qr page");
            assert!(
                list.commands
                    .iter()
                    .any(|c| matches!(c, rocx_paint_ir::DisplayCommand::FillPath { .. })),
                "expected barcode vector FillPath commands (sandboxed={sandboxed})"
            );
            let page = &layout.pages[0];
            let tile = rasterize_page_tile(
                &list,
                &TileRequest {
                    scale_factor: 1.0,
                    origin_px: (0, 0),
                    width_px: page.width_pt.ceil() as u32,
                    height_px: page.height_pt.ceil() as u32,
                },
                &FontRegistryGlyphProvider(session.fonts()),
            )
            .expect("rasterize qr page");
            assert!(
                count_dark_pixels_in_tile(&tile) > 200,
                "QR code must render dark pixels, not an empty image (sandboxed={sandboxed})"
            );

            // Update to Code128 and verify new SVG part is also predecoded and rasterized.
            exec(
                &mut session,
                "barcode.update",
                json!({
                    "drawingId": did,
                    "symbology": "code128",
                    "payload": "ROCX-128",
                    "fgHex": "000000",
                    "bgHex": "FFFFFF",
                    "showHumanText": true,
                    "widthEmu": 2_743_200,
                    "heightEmu": 914_400,
                }),
            )
            .expect("update code128");
            let layout2 = session.ensure_layout().expect("layout2").clone();
            let mut opts2 = PaintOptions::default();
            session.apply_sandbox_media_to_paint_options(&mut opts2);
            let list2 =
                paint_single_page_layout(&layout2, 0, session.package(), session.fonts(), &opts2)
                    .expect("paint code128 page");
            let tile2 = rasterize_page_tile(
                &list2,
                &TileRequest {
                    scale_factor: 1.0,
                    origin_px: (0, 0),
                    width_px: layout2.pages[0].width_pt.ceil() as u32,
                    height_px: layout2.pages[0].height_pt.ceil() as u32,
                },
                &FontRegistryGlyphProvider(session.fonts()),
            )
            .expect("rasterize code128 page");
            assert!(
                count_dark_pixels_in_tile(&tile2) > 200,
                "Code128 must render dark pixels (sandboxed={sandboxed})"
            );

            // Undo back to QR code and verify image1.svg still paints cleanly under strict sandbox.
            exec(&mut session, "edit.undo", json!({})).expect("undo update");
            let media1 = PartId::new("word/media/image1.svg").unwrap();
            assert!(session.package().raw_part(&media1).is_some());
            let layout3 = session.ensure_layout().expect("layout3").clone();
            let mut opts3 = PaintOptions::default();
            session.apply_sandbox_media_to_paint_options(&mut opts3);
            let list3 =
                paint_single_page_layout(&layout3, 0, session.package(), session.fonts(), &opts3)
                    .expect("paint undo page");
            assert!(
                list3
                    .commands
                    .iter()
                    .any(|c| matches!(c, rocx_paint_ir::DisplayCommand::FillPath { .. })),
                "undo should restore predecoded media (sandboxed={sandboxed})"
            );
        }
    }

    #[test]
    fn issue6_sequential_inline_image_inserts_preserve_forward_order() {
        let mut session = blank_session();
        let png1 = make_png_header_bytes(12, 12);
        let png2 = make_png_header_bytes(24, 12);
        let png3 = make_png_header_bytes(36, 12);

        let mut inserted_ids = Vec::new();
        for (name, bytes) in [("img1", png1), ("img2", png2), ("img3", png3)] {
            let out = exec(
                &mut session,
                "image.insert",
                json!({
                    "bytesBase64": base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes),
                    "contentType": "image/png",
                    "name": name,
                }),
            )
            .expect("image.insert");
            inserted_ids.push(rocx_contracts::NodeId(
                out.data["drawingId"].as_u64().expect("drawingId"),
            ));
        }

        let part = session.package().main_part();
        let para_id = session.store().body().index().paragraphs()[0];
        let para = rocx_store::ops::find_element_in_part(part, para_id).expect("paragraph");
        let mut doc_order = Vec::new();
        fn collect_drawings(elem: &OoxmlElement, out: &mut Vec<rocx_contracts::NodeId>) {
            if elem.kind == rocx_store::NodeKind::Drawing {
                out.push(elem.id);
                return;
            }
            for child in &elem.children {
                if let OoxmlNode::Element(ce) = child {
                    collect_drawings(ce, out);
                }
            }
        }
        collect_drawings(para, &mut doc_order);
        assert_eq!(
            doc_order, inserted_ids,
            "sequential inline image.insert calls must keep forward [img1, img2, img3] order"
        );
    }

    #[test]
    fn insert_shape_supports_arrow_heads_and_expanded_preset_categories() {
        let mut session = blank_session();
        let arrow = exec(
            &mut session,
            "insert.shape",
            json!({
                "preset": "line",
                "widthEmu": 914_400,
                "heightEmu": 914_400,
                "fillHex": null,
                "headEnd": "triangle",
                "tailEnd": "triangle",
            }),
        )
        .expect("insert double arrow line");
        let doc_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).expect("serialize xml"),
        )
        .expect("utf8 xml");
        assert!(arrow.data["drawingId"].is_u64());
        assert!(doc_xml.contains(r#"<a:headEnd type="triangle"/>"#));
        assert!(doc_xml.contains(r#"<a:tailEnd type="triangle"/>"#));

        for prst in ["flowChartDecision", "mathPlus", "actionButtonHome"] {
            let out = exec(&mut session, "insert.shape", json!({ "preset": prst }))
                .expect("insert expanded shape");
            assert_eq!(out.data["preset"], prst);
        }

        assert!(
            exec(
                &mut session,
                "insert.shape",
                json!({ "preset": "line", "headEnd": "invalid" })
            )
            .is_err()
        );
    }

    struct MasterTestDirGuard(std::path::PathBuf);

    impl MasterTestDirGuard {
        fn new(tag: &str) -> Self {
            Self(temp_master_dir(tag))
        }

        fn path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for MasterTestDirGuard {
        fn drop(&mut self) {
            fn clear_readonly(dir: &std::path::Path) {
                if let Ok(entries) = std::fs::read_dir(dir) {
                    for entry in entries.flatten() {
                        let p = entry.path();
                        if let Ok(meta) = std::fs::metadata(&p) {
                            let mut perms = meta.permissions();
                            if perms.readonly() {
                                perms.set_readonly(false);
                                let _ = std::fs::set_permissions(&p, perms);
                            }
                            if meta.is_dir() {
                                clear_readonly(&p);
                            }
                        }
                    }
                }
            }
            clear_readonly(&self.0);
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn new_confined_master_session(dir: &std::path::Path) -> EditorSession {
        let pkg = rocx_store::new_document_from_template(
            &rocx_store::embedded_default_normal_dotx(),
            None,
            true,
        )
        .expect("template pkg");
        EditorSession::from_package(
            pkg,
            None,
            crate::SessionConfig {
                sandbox: crate::PathSandbox::confined(
                    vec![dir.to_path_buf()],
                    vec![dir.to_path_buf()],
                ),
                ..crate::SessionConfig::default()
            },
        )
        .expect("confined master session")
    }

    fn write_headed_chapter_docx(path: &std::path::Path, heading: &str, body_paragraphs: &[&str]) {
        let pkg = rocx_store::new_document_from_template(
            &rocx_store::embedded_default_normal_dotx(),
            None,
            true,
        )
        .expect("chapter template pkg");
        let mut s = EditorSession::from_package(pkg, None, crate::SessionConfig::default()).unwrap();
        exec(&mut s, "edit.insertText", json!({ "text": heading })).unwrap();
        exec(&mut s, "style.apply", json!({ "styleId": "Heading1" })).unwrap();
        for body_text in body_paragraphs {
            exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
            exec(&mut s, "style.apply", json!({ "styleId": "Normal" })).unwrap();
            exec(&mut s, "edit.insertText", json!({ "text": body_text })).unwrap();
        }
        let bytes = s.package().to_bytes().unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    fn read_docx_all_text(path: &std::path::Path) -> String {
        let bytes = std::fs::read(path).expect("read docx");
        let (pkg, _) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::default()).expect("parse docx");
        let mut out = String::new();
        for p in pkg.main_part().root.children.iter() {
            fn walk_text(n: &OoxmlNode, buf: &mut String) {
                match n {
                    OoxmlNode::Text(t) => buf.push_str(&t.value),
                    OoxmlNode::Element(e) => {
                        if e.kind == rocx_store::NodeKind::Paragraph {
                            let s = rocx_store::project_final_paragraph_text(e);
                            if !s.is_empty() {
                                if !buf.is_empty() {
                                    buf.push('\n');
                                }
                                buf.push_str(&s);
                            }
                            return;
                        }
                        for c in &e.children {
                            walk_text(c, buf);
                        }
                    }
                }
            }
            walk_text(p, &mut out);
        }
        out
    }

    fn move_caret_to_para(session: &mut EditorSession, para_id: rocx_contracts::NodeId, utf16_offset: u32) {
        let part_id = session.package().main_part_id().clone();
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: para_id,
                    utf16_offset,
                },
            ))
            .expect("set selection");
    }

    #[test]
    fn master_doc_expand_unified_layout_toc_find_pdf_edit_and_save_preserves_links() {
        let guard = MasterTestDirGuard::new("expand_save");
        let dir = guard.path();
        let ch1_path = dir.join("ch1.docx");
        let ch2_path = dir.join("ch2.docx");
        write_headed_chapter_docx(&ch1_path, "Chapter One Alpha", &["First chapter body."]);
        write_headed_chapter_docx(&ch2_path, "Chapter Two Beta", &["Second chapter body."]);

        let mut session = new_confined_master_session(dir);
        let master_path = dir.join("master.docx");
        exec(
            &mut session,
            "file.saveAs",
            json!({ "path": master_path.to_string_lossy() }),
        )
        .unwrap();

        exec(&mut session, "edit.insertText", json!({ "text": "Book Preface" })).unwrap();
        exec(&mut session, "insert.toc", json!({ "insertAfter": true })).unwrap();
        exec(&mut session, "master.insertSubDocument", json!({ "targetPath": "ch1.docx" })).unwrap();
        exec(&mut session, "master.insertSubDocument", json!({ "targetPath": "ch2.docx" })).unwrap();
        exec(&mut session, "file.save", json!({})).unwrap();

        let expanded = exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
        assert_eq!(expanded.data["expanded"], json!(true));
        assert_eq!(expanded.data["chapterCount"], json!(2));
        assert!(session.is_master_expanded());

        let listed = exec(&mut session, "master.listSubDocuments", json!({})).unwrap();
        assert_eq!(listed.data["expanded"], json!(true));
        assert_eq!(listed.data["count"], json!(2));
        assert_eq!(listed.data["subDocuments"][0]["locked"], json!(false));
        assert_eq!(listed.data["subDocuments"][0]["dirty"], json!(false));

        // Unified TOC, Find, Layout, and PDF Export.
        exec(&mut session, "fields.updateAll", json!({})).unwrap();
        let find_res = exec(&mut session, "doc.find", json!({ "query": "Chapter Two Beta" })).unwrap();
        assert!(find_res.data["totalMatches"].as_u64().unwrap_or(0) >= 1);
        let layout = session.ensure_print_layout_arc().expect("unified print layout");
        assert!(!layout.pages.is_empty());

        let pdf_path = dir.join("book.pdf");
        session
            .export_to_path_with_format(&pdf_path, rocx_io::FormatId::Pdf)
            .expect("export pdf");
        let pdf_bytes = std::fs::read(&pdf_path).expect("read pdf");
        assert!(pdf_bytes.starts_with(b"%PDF-"));

        // Edit inside Chapter 1's second block ("First chapter body.").
        let ch1_body_id = session.master_expansion_state().entries[0].owned_block_ids[1];
        move_caret_to_para(&mut session, ch1_body_id, 0);
        exec(&mut session, "edit.insertText", json!({ "text": "EDITED " })).unwrap();

        let listed_dirty = exec(&mut session, "master.listSubDocuments", json!({})).unwrap();
        assert_eq!(listed_dirty.data["subDocuments"][0]["dirty"], json!(true));
        assert_eq!(listed_dirty.data["subDocuments"][1]["dirty"], json!(false));

        // Save keeps expanded in-memory view, writes collapsed <w:subDoc> master & updated ch1 on disk.
        exec(&mut session, "file.save", json!({})).unwrap();
        assert!(session.is_master_expanded());
        assert!(!session.master_expansion_state().entries[0].dirty);

        let disk_master_bytes = std::fs::read(&master_path).unwrap();
        let (disk_master_pkg, _) =
            OoxmlPackage::from_bytes(&disk_master_bytes, &ResourceLimits::default()).unwrap();
        let disk_links = rocx_store::list_master_subdocs(&disk_master_pkg);
        assert_eq!(disk_links.len(), 2);
        assert_eq!(disk_links[0].target_path, "ch1.docx");
        assert_eq!(disk_links[1].target_path, "ch2.docx");

        let ch1_disk_text = read_docx_all_text(&ch1_path);
        assert!(
            ch1_disk_text.contains("EDITED First chapter body."),
            "expected saved ch1 text, got `{ch1_disk_text}`"
        );
    }

    #[test]
    fn master_doc_collapse_save_discard_and_dirty_error() {
        let guard = MasterTestDirGuard::new("collapse_dirty");
        let dir = guard.path();
        let ch1_path = dir.join("ch1.docx");
        write_headed_chapter_docx(&ch1_path, "Ch1 Title", &["Original body"]);

        let mut session = new_confined_master_session(dir);
        let master_path = dir.join("master.docx");
        exec(&mut session, "file.saveAs", json!({ "path": master_path.to_string_lossy() })).unwrap();
        exec(&mut session, "master.insertSubDocument", json!({ "targetPath": "ch1.docx" })).unwrap();
        exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();

        let ch1_body_id = session.master_expansion_state().entries[0].owned_block_ids[1];
        move_caret_to_para(&mut session, ch1_body_id, 0);
        exec(&mut session, "edit.insertText", json!({ "text": "DISCARD_ME " })).unwrap();

        let err = exec(
            &mut session,
            "master.collapseSubDocuments",
            json!({ "saveChanges": false, "discardChanges": false }),
        )
        .expect_err("dirty subdoc without save or discard must fail");
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
        assert!(session.is_master_expanded());

        let discarded = exec(
            &mut session,
            "master.collapseSubDocuments",
            json!({ "saveChanges": false, "discardChanges": true }),
        )
        .unwrap();
        assert_eq!(discarded.data["expanded"], json!(false));
        assert_eq!(discarded.data["savedCount"], json!(0));
        assert!(!session.is_master_expanded());
        assert!(!read_docx_all_text(&ch1_path).contains("DISCARD_ME"));

        // Re-expand, edit, and collapse with default saveChanges=true.
        exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
        let ch1_body_id2 = session.master_expansion_state().entries[0].owned_block_ids[1];
        move_caret_to_para(&mut session, ch1_body_id2, 0);
        exec(&mut session, "edit.insertText", json!({ "text": "PERSIST_ME " })).unwrap();

        let saved = exec(&mut session, "master.collapseSubDocuments", json!({})).unwrap();
        assert_eq!(saved.data["expanded"], json!(false));
        assert_eq!(saved.data["savedCount"], json!(1));
        assert!(read_docx_all_text(&ch1_path).contains("PERSIST_ME Original body"));
    }

    #[test]
    fn master_doc_locks_os_readonly_and_cross_boundary_guards() {
        let guard = MasterTestDirGuard::new("locks_guards");
        let dir = guard.path();
        let ch1_path = dir.join("ch1.docx");
        let ch2_path = dir.join("ch2.docx");
        write_headed_chapter_docx(&ch1_path, "Ch1", &["Ch1 para 2"]);
        write_headed_chapter_docx(&ch2_path, "Ch2", &["Ch2 para 2"]);

        // Mark ch2.docx OS read-only before expanding.
        let mut perms = std::fs::metadata(&ch2_path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&ch2_path, perms).unwrap();

        let mut session = new_confined_master_session(dir);
        let master_path = dir.join("master.docx");
        exec(&mut session, "file.saveAs", json!({ "path": master_path.to_string_lossy() })).unwrap();
        let ins1 = exec(&mut session, "master.insertSubDocument", json!({ "targetPath": "ch1.docx" })).unwrap();
        let ins2 = exec(&mut session, "master.insertSubDocument", json!({ "targetPath": "ch2.docx" })).unwrap();
        let r1 = ins1.data["relId"].as_str().unwrap().to_owned();
        let r2 = ins2.data["relId"].as_str().unwrap().to_owned();

        exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
        assert!(!session.subdoc_lock_state(&r1));
        assert!(session.subdoc_lock_state(&r2));
        assert!(session.master_expansion_state().entries[1].os_read_only);
        assert!(session.print_layout_options().locked_subdoc_rel_ids.contains(&r2));
        assert!(!session.print_layout_options().locked_subdoc_rel_ids.contains(&r1));

        // Caret inside locked Ch2 blocks editing, formatting, delete, and check_selection_editable.
        let ch2_p0 = session.master_expansion_state().entries[1].owned_block_ids[0];
        let ch2_p1 = session.master_expansion_state().entries[1].owned_block_ids[1];
        move_caret_to_para(&mut session, ch2_p0, 0);
        assert_eq!(
            crate::commands::check_selection_editable(&session),
            Some("disabledReason.viewing")
        );
        assert_eq!(
            exec(&mut session, "edit.insertText", json!({ "text": "x" }))
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::Rejected
        );
        assert_eq!(
            exec(&mut session, "text.bold", json!({}))
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::Rejected
        );
        assert_eq!(
            exec(&mut session, "edit.deleteBackward", json!({}))
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::Rejected
        );

        // Locking Ch1 via master.setSubDocumentLock blocks edits in Ch1 too.
        exec(&mut session, "master.setSubDocumentLock", json!({ "relId": r1, "locked": true })).unwrap();
        let ch1_p0 = session.master_expansion_state().entries[0].owned_block_ids[0];
        let ch1_p1 = session.master_expansion_state().entries[0].owned_block_ids[1];
        move_caret_to_para(&mut session, ch1_p0, 0);
        assert_eq!(
            exec(&mut session, "edit.insertText", json!({ "text": "blocked" }))
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::Rejected
        );

        // Unlock Ch1 and Ch2 (with syncFileReadOnly=true).
        exec(&mut session, "master.setSubDocumentLock", json!({ "relId": r1, "locked": false })).unwrap();
        let unlock2 = exec(
            &mut session,
            "master.setSubDocumentLock",
            json!({ "relId": r2, "locked": false, "syncFileReadOnly": true }),
        )
        .unwrap();
        assert_eq!(unlock2.data["osReadOnly"], json!(false));
        assert!(!std::fs::metadata(&ch2_path).unwrap().permissions().readonly());

        // Cross-boundary selection delete must reject cleanly.
        let part_id = session.package().main_part_id().clone();
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: ch1_p1,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: ch2_p0,
                        utf16_offset: 1,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        assert_eq!(
            exec(&mut session, "edit.deleteBackward", json!({}))
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::Rejected
        );

        // Deleting all blocks of Ch1 or joining across boundary must reject cleanly.
        let del_all_err = session.transact_story(
            StoryScope::Body,
            vec![
                rocx_store::TreeDocOp::DeleteBlock { block_id: ch1_p0 },
                rocx_store::TreeDocOp::DeleteBlock { block_id: ch1_p1 },
            ],
            rocx_store::TransactionOptions::interactive(),
        );
        assert!(del_all_err.is_err());

        let join_err = session.transact_story(
            StoryScope::Body,
            vec![rocx_store::TreeDocOp::JoinParagraphs {
                first_id: ch1_p1,
                second_id: ch2_p0,
            }],
            rocx_store::TransactionOptions::interactive(),
        );
        assert!(join_err.is_err());

        // Unlocked Ch2 is now editable!
        move_caret_to_para(&mut session, ch2_p1, 0);
        exec(&mut session, "edit.insertText", json!({ "text": "Unlocked " })).unwrap();
        assert!(session.master_expansion_state().entries[1].dirty);
    }

    #[test]
    fn master_doc_undo_redo_across_expand_edit_collapse() {
        let guard = MasterTestDirGuard::new("undo_redo");
        let dir = guard.path();
        let ch1_path = dir.join("ch1.docx");
        write_headed_chapter_docx(&ch1_path, "Undo Chapter", &["Initial line"]);

        let mut session = new_confined_master_session(dir);
        let master_path = dir.join("master.docx");
        exec(&mut session, "file.saveAs", json!({ "path": master_path.to_string_lossy() })).unwrap();
        exec(&mut session, "master.insertSubDocument", json!({ "targetPath": "ch1.docx" })).unwrap();

        assert!(!session.is_master_expanded());
        exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
        assert!(session.is_master_expanded());

        let ch1_body = session.master_expansion_state().entries[0].owned_block_ids[1];
        move_caret_to_para(&mut session, ch1_body, 0);
        exec(&mut session, "edit.insertText", json!({ "text": "Updated " })).unwrap();
        assert!(session.master_expansion_state().entries[0].dirty);

        exec(
            &mut session,
            "master.collapseSubDocuments",
            json!({ "saveChanges": false, "discardChanges": true }),
        )
        .unwrap();
        assert!(!session.is_master_expanded());

        // Undo collapse -> expanded + dirty.
        assert!(session.undo().is_some());
        assert!(session.is_master_expanded());
        assert!(session.master_expansion_state().entries[0].dirty);

        // Undo edit -> expanded + clean.
        assert!(session.undo().is_some());
        assert!(session.is_master_expanded());
        assert!(!session.master_expansion_state().entries[0].dirty);

        // Undo expand -> collapsed + link intact.
        assert!(session.undo().is_some());
        assert!(!session.is_master_expanded());
        assert_eq!(rocx_store::list_master_subdocs(session.package()).len(), 1);

        // Redo expand -> edit -> collapse.
        assert!(session.redo().is_some());
        assert!(session.is_master_expanded());
        assert!(!session.master_expansion_state().entries[0].dirty);

        assert!(session.redo().is_some());
        assert!(session.is_master_expanded());
        assert!(session.master_expansion_state().entries[0].dirty);

        assert!(session.redo().is_some());
        assert!(!session.is_master_expanded());
        assert_eq!(rocx_store::list_master_subdocs(session.package()).len(), 1);
    }

    #[test]
    fn master_doc_create_split_merge_insert_at_selection_and_uri_sandbox_resolution() {
        let guard = MasterTestDirGuard::new("create_split_merge_uri");
        let root_dir = guard.path();
        let book_dir = root_dir.join("book");
        let shared_dir = root_dir.join("shared");
        std::fs::create_dir_all(&book_dir).unwrap();
        std::fs::create_dir_all(&shared_dir).unwrap();

        let outside_dir = temp_master_dir("outside_uri_escape");
        let outside_docx = outside_dir.join("secret.docx");
        write_headed_chapter_docx(&outside_docx, "Secret", &["Outside"]);

        // 1. URI %20, file:///, and ../ inside sandbox read root.
        let ch_space_path = book_dir.join("Chapter One.docx");
        let ch_sibling_path = shared_dir.join("Sibling Ch.docx");
        let ch_file_uri_path = book_dir.join("Uri Chapter.docx");
        write_headed_chapter_docx(&ch_space_path, "Space Chapter", &["Body A", "Body B"]);
        write_headed_chapter_docx(&ch_sibling_path, "Sibling Chapter", &["Sibling body"]);
        write_headed_chapter_docx(&ch_file_uri_path, "URI Chapter", &["URI body"]);

        let mut session = new_confined_master_session(root_dir);
        let master_path = book_dir.join("master.docx");
        exec(&mut session, "file.saveAs", json!({ "path": master_path.to_string_lossy() })).unwrap();

        // Insert two paragraphs and test atSelection=true between them.
        exec(&mut session, "edit.insertText", json!({ "text": "Para One" })).unwrap();
        exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "Para Two" })).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        move_caret_to_para(&mut session, p0, 0);

        let ins_at_sel = exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "Chapter%20One.docx", "atSelection": true }),
        )
        .unwrap();
        let subdoc_node_id = rocx_contracts::NodeId(ins_at_sel.data["nodeId"].as_u64().unwrap());
        let body_elem =
            crate::commands::outline::find_body_element(session.package()).unwrap();
        let second_child = body_elem.children[1].as_element().unwrap();
        assert!(
            second_child
                .children
                .iter()
                .any(|c| c.id() == subdoc_node_id),
            "atSelection must insert <w:p><w:subDoc/></w:p> right after p0"
        );

        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "../shared/Sibling%20Ch.docx" }),
        )
        .unwrap();
        let file_uri = rocx_store::encode_subdoc_target_uri(&format!(
            "file:///{}",
            ch_file_uri_path.to_string_lossy().replace('\\', "/")
        ));
        exec(&mut session, "master.insertSubDocument", json!({ "targetPath": file_uri })).unwrap();

        // Hostile URI / traversal outside sandbox must fail.
        for bad in [
            "../../outside.docx",
            "http://evil.com/ch.docx",
            r"\\server\share\ch.docx",
            "not_docx.txt",
        ] {
            assert!(
                exec(&mut session, "master.insertSubDocument", json!({ "targetPath": bad })).is_err(),
                "hostile target `{bad}` must reject"
            );
        }

        // Expand all 3 URI-encoded chapters cleanly.
        let exp = exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
        assert_eq!(exp.data["chapterCount"], json!(3));

        // Split first subdocument before its 2nd paragraph ("Body A").
        let first_rel = session.master_expansion_state().entries[0].rel_id.clone();
        let first_p0 = session.master_expansion_state().entries[0].owned_block_ids[0];
        let first_p1 = session.master_expansion_state().entries[0].owned_block_ids[1];
        assert!(
            exec(
                &mut session,
                "master.splitSubDocument",
                json!({ "relId": first_rel, "splitBeforeNodeId": first_p0 }),
            )
            .is_err(),
            "splitting at first block must fail"
        );
        let split_res = exec(
            &mut session,
            "master.splitSubDocument",
            json!({ "relId": first_rel, "splitBeforeNodeId": first_p1 }),
        )
        .unwrap();
        let split_new_rel = split_res.data["newRelId"].as_str().unwrap().to_owned();
        let split_disk_path = std::path::PathBuf::from(split_res.data["resolvedPath"].as_str().unwrap());
        assert!(split_disk_path.exists());
        assert_eq!(session.master_expansion_state().entries.len(), 4);

        // Non-contiguous merge must reject; contiguous merge of first two must succeed.
        let third_rel = session.master_expansion_state().entries[2].rel_id.clone();
        assert!(
            exec(
                &mut session,
                "master.mergeSubDocuments",
                json!({ "relIds": [first_rel.clone(), third_rel] }),
            )
            .is_err()
        );
        let merge_res = exec(
            &mut session,
            "master.mergeSubDocuments",
            json!({ "relIds": [first_rel.clone(), split_new_rel] }),
        )
        .unwrap();
        assert_eq!(merge_res.data["count"], json!(3));
        assert!(split_disk_path.exists(), "absorbed .docx must remain untouched on disk");
        assert!(read_docx_all_text(&ch_space_path).contains("Body A"));
        assert!(read_docx_all_text(&ch_space_path).contains("Body B"));

        // Collapse and test master.createSubDocument on Heading 1 + body paragraph (non-colliding).
        exec(&mut session, "master.collapseSubDocuments", json!({ "saveChanges": true })).unwrap();

        let p_end = *session.store().body().index().paragraphs().last().unwrap();
        move_caret_to_para(&mut session, p_end, 0);
        exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "Chapter Alpha" })).unwrap();
        exec(&mut session, "style.apply", json!({ "styleId": "Heading1" })).unwrap();
        exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
        exec(&mut session, "style.apply", json!({ "styleId": "Normal" })).unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "Alpha details" })).unwrap();

        let paras_now = session.store().body().index().paragraphs().to_vec();
        let h_alpha = paras_now[paras_now.len() - 2];
        move_caret_to_para(&mut session, h_alpha, 0);
        let created1 = exec(&mut session, "master.createSubDocument", json!({})).unwrap();
        assert_eq!(created1.data["targetPath"], json!("Chapter_Alpha.docx"));
        assert!(book_dir.join("Chapter_Alpha.docx").exists());
        assert!(read_docx_all_text(&book_dir.join("Chapter_Alpha.docx")).contains("Alpha details"));

        // Second createSubDocument with same heading produces Chapter_Alpha_2.docx.
        let p_end2 = *session.store().body().index().paragraphs().last().unwrap();
        move_caret_to_para(&mut session, p_end2, 0);
        exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "Chapter Alpha" })).unwrap();
        exec(&mut session, "style.apply", json!({ "styleId": "Heading1" })).unwrap();
        let h_alpha2 = *session.store().body().index().paragraphs().last().unwrap();
        move_caret_to_para(&mut session, h_alpha2, 0);
        let created2 = exec(&mut session, "master.createSubDocument", json!({})).unwrap();
        assert_eq!(created2.data["targetPath"], json!("Chapter_Alpha_2.docx"));
        assert!(book_dir.join("Chapter_Alpha_2.docx").exists());

        // Expanded createSubDocument + undo/redo roundtrip.
        exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
        let p0_exp = session.store().body().index().paragraphs()[0];
        move_caret_to_para(&mut session, p0_exp, 0);
        let created_exp = exec(
            &mut session,
            "master.createSubDocument",
            json!({ "startBlockId": p0_exp.0, "endBlockId": p0_exp.0 }),
        )
        .unwrap();
        let exp_count = created_exp.data["count"].as_u64().unwrap();
        assert!(session.undo().is_some());
        assert_eq!(
            session.master_expansion_state().entries.len() as u64,
            exp_count - 1
        );
        assert!(session.redo().is_some());
        assert_eq!(
            session.master_expansion_state().entries.len() as u64,
            exp_count
        );

        let _ = std::fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn master_convert_to_master_non_destructive_preserves_review_markup_and_enforces_guards() {
        let guard = MasterTestDirGuard::new("convert_to_master");
        let dir = guard.path();
        let out_dir = dir.join("converted");
        let outside_dir = dir.join("outside_escape");
        std::fs::create_dir_all(&out_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let source_path = dir.join("source_book.docx");
        let body_xml = r#"
            <w:p><w:r><w:t>Preamble Title</w:t></w:r></w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter One</w:t></w:r></w:p>
            <w:p>
                <w:commentRangeStart w:id="1"/>
                <w:r><w:t>Reviewed text </w:t></w:r>
                <w:ins w:id="2" w:author="Reviewer" w:date="2026-01-01T00:00:00Z"><w:r><w:t>inserted</w:t></w:r></w:ins>
                <w:commentRangeEnd w:id="1"/>
                <w:r><w:commentReference w:id="1"/></w:r>
            </w:p>
            <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Chapter Two</w:t></w:r></w:p>
            <w:p><w:r><w:t>Second chapter content</w:t></w:r></w:p>
        "#;
        let comments_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:comments xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:comment w:id="1" w:author="Reviewer" w:date="2026-01-01T00:00:00Z" w:initials="R"><w:p><w:r><w:t>Check wording</w:t></w:r></w:p></w:comment></w:comments>"#;
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/comments.xml" ContentType="{}"/></Types>"#,
            rocx_store::CONTENT_TYPE_COMMENTS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{}" Target="comments.xml"/></Relationships>"#,
            rocx_store::REL_TYPE_COMMENTS
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><w:body>{body_xml}<w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let source_bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
            ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
        ])
        .unwrap();
        std::fs::write(&source_path, &source_bytes).unwrap();

        let sandbox = crate::sandbox::PathSandbox::confined(
            vec![dir.to_path_buf()],
            vec![dir.to_path_buf(), out_dir.clone()],
        );
        let cfg = SessionConfig {
            sandbox,
            ..SessionConfig::default()
        };
        let (source_pkg, _) =
            OoxmlPackage::from_bytes(&source_bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut session =
            EditorSession::from_package(source_pkg, Some(source_path.clone()), cfg).unwrap();
        // Verify conversion works even in read-only viewing mode AND with trackRevisions active.
        session.set_viewing_mode(true);
        assert!(session.can_execute(&cmd("master.convertToMaster")).enabled);

        let rev_before = session.snapshot().revision;
        let outcome = exec(
            &mut session,
            "master.convertToMaster",
            json!({
                "targetDir": out_dir.to_string_lossy(),
                "folderLayout": "subdocsInSubfolder",
                "subfolderName": "chapters",
                "masterFilename": "BookMaster.docx",
                "prefix": "part_",
                "splitStartBlocks": [1, 3],
                "keepPreambleInMaster": true,
            }),
        )
        .unwrap();

        assert!(!outcome.changed);
        assert_eq!(session.snapshot().revision, rev_before);
        assert!(!rocx_store::package_has_subdocs(session.package()));
        assert_eq!(std::fs::read(&source_path).unwrap(), source_bytes);
        assert_eq!(outcome.data["subdocCount"], json!(2));
        assert_eq!(outcome.data["preambleBlocks"], json!(1));

        let master_out = out_dir.join("BookMaster.docx");
        let sub1_out = out_dir.join("chapters").join("part_01_Chapter_One.docx");
        let sub2_out = out_dir.join("chapters").join("part_02_Chapter_Two.docx");
        assert!(master_out.exists());
        assert!(sub1_out.exists());
        assert!(sub2_out.exists());

        let (master_pkg, _) =
            OoxmlPackage::from_bytes(&std::fs::read(&master_out).unwrap(), &ResourceLimits::DEFAULT)
                .unwrap();
        rocx_store::validate_package_invariants(&master_pkg).unwrap();
        let links = rocx_store::list_master_subdocs(&master_pkg);
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].target_path, "chapters/part_01_Chapter_One.docx");
        assert_eq!(links[1].target_path, "chapters/part_02_Chapter_Two.docx");

        let sub1_bytes = std::fs::read(&sub1_out).unwrap();
        let (sub1_pkg, _) = OoxmlPackage::from_bytes(&sub1_bytes, &ResourceLimits::DEFAULT).unwrap();
        rocx_store::validate_package_invariants(&sub1_pkg).unwrap();
        let sub1_doc_xml = rocx_store::serialize_ooxml_element(&sub1_pkg.main_part().root)
            .expect("serialize sub1 document");
        let sub1_text = read_docx_all_text(&sub1_out);
        assert!(sub1_text.contains("Chapter One"));
        assert!(sub1_text.contains("Reviewed text"));
        assert!(
            sub1_pkg
                .part(&rocx_contracts::PartId::new("word/comments.xml").unwrap())
                .is_some(),
            "subdocument 1 must preserve word/comments.xml"
        );
        assert!(
            sub1_doc_xml.contains("<w:ins"),
            "subdocument 1 must preserve tracked insertion"
        );

        // Overwrite protection rejects re-running without overwriteExisting: true
        let collide_err = exec(
            &mut session,
            "master.convertToMaster",
            json!({
                "targetDir": out_dir.to_string_lossy(),
                "folderLayout": "subdocsInSubfolder",
                "subfolderName": "chapters",
                "masterFilename": "BookMaster.docx",
                "prefix": "part_",
                "splitStartBlocks": [1, 3],
                "keepPreambleInMaster": true,
            }),
        )
        .expect_err("must reject existing output without overwriteExisting");
        assert_eq!(collide_err.control_error_code(), ControlErrorCode::Rejected);

        // Explicit overwriteExisting: true + keepPreambleInMaster: false + subdocFilenames works
        let overwrite_ok = exec(
            &mut session,
            "master.convertToMaster",
            json!({
                "targetDir": out_dir.to_string_lossy(),
                "folderLayout": "subdocsInSubfolder",
                "subfolderName": "chapters",
                "masterFilename": "BookMaster.docx",
                "splitStartBlocks": [1, 3],
                "keepPreambleInMaster": false,
                "overwriteExisting": true,
                "subdocFilenames": ["Custom_One.docx", "Custom_Two.docx"],
            }),
        )
        .unwrap();
        assert_eq!(overwrite_ok.data["preambleBlocks"], json!(0));
        assert!(out_dir.join("chapters").join("Custom_One.docx").exists());

        // Source collision rejected even with overwriteExisting: true
        let src_collide = exec(
            &mut session,
            "master.convertToMaster",
            json!({
                "targetDir": dir.to_string_lossy(),
                "masterFilename": "source_book.docx",
                "splitStartBlocks": [1, 3],
                "overwriteExisting": true,
            }),
        )
        .expect_err("must never overwrite active source document");
        assert_eq!(src_collide.control_error_code(), ControlErrorCode::Rejected);

        // Sandbox escape outside write_roots rejected
        let escape_dir = guard.path().parent().unwrap().join("outside_sandbox_target");
        let sandbox_err = exec(
            &mut session,
            "master.convertToMaster",
            json!({
                "targetDir": escape_dir.to_string_lossy(),
                "masterFilename": "Master.docx",
                "splitStartBlocks": [1, 3],
            }),
        )
        .expect_err("must reject targetDir outside sandbox");
        assert_eq!(sandbox_err.control_error_code(), ControlErrorCode::Rejected);
    }

    fn build_custom_dotx_bytes(
        theme_id: &str,
        heading_color: &str,
        extra_style_id: &str,
        pg_w_twips: i32,
        pg_h_twips: i32,
    ) -> Vec<u8> {
        let pkg = rocx_store::new_document_from_template(
            &rocx_store::embedded_default_normal_dotx(),
            None,
            true,
        )
        .expect("base template pkg");
        let mut s = EditorSession::from_package(pkg, None, crate::SessionConfig::default()).unwrap();
        exec(&mut s, "design.applyTheme", json!({ "theme": theme_id })).unwrap();
        exec(
            &mut s,
            "style.modify",
            json!({
                "styleId": "Heading1",
                "rPr": [{ "local_name": "color", "attributes": { "val": heading_color } }]
            }),
        )
        .unwrap();
        exec(
            &mut s,
            "style.create",
            json!({
                "styleId": extra_style_id,
                "name": extra_style_id,
                "kind": "paragraph",
                "rPr": [{ "local_name": "color", "attributes": { "val": heading_color } }]
            }),
        )
        .unwrap();
        exec(
            &mut s,
            "section.pageSetupExtended",
            json!({
                "pageWidthTwips": pg_w_twips,
                "pageHeightTwips": pg_h_twips
            }),
        )
        .unwrap();
        let dotx = rocx_store::convert_to_template(s.package()).expect("convert to dotx");
        dotx.to_bytes().expect("serialize dotx")
    }

    fn style_color_val(pkg: &OoxmlPackage, style_id: &str) -> Option<String> {
        rocx_store::get_style(pkg, style_id).and_then(|def| {
            def.r_pr.into_iter().find_map(|prop| {
                (prop.local_name == "color")
                    .then(|| prop.attributes.get("val").cloned())
                    .flatten()
            })
        })
    }

    fn package_settings_has_child(pkg: &OoxmlPackage, local_name: &str) -> bool {
        let Some(settings_id) = pkg
            .relationships()
            .for_owner(Some(pkg.main_part_id()))
            .iter()
            .find(|r| r.rel_type == rocx_store::REL_TYPE_SETTINGS)
            .and_then(|r| {
                rocx_contracts::PartId::new(format!(
                    "word/{}",
                    r.raw_target.trim_start_matches('/')
                ))
                .ok()
            })
        else {
            return false;
        };
        let Some(part) = pkg.part(&settings_id) else {
            return false;
        };
        part.root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.local_name.as_ref() == local_name)
    }

    fn package_pg_sz(pkg: &OoxmlPackage) -> Option<(String, String)> {
        let body = super::super::outline::find_body_element(pkg)?;
        let sect = body
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))?;
        let pg_sz = sect
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pgSz"))?;
        Some((
            pg_sz.wml_attr("w")?.to_owned(),
            pg_sz.wml_attr("h")?.to_owned(),
        ))
    }

    #[test]
    fn master_apply_template_to_all_dotx_updates_master_and_unlocked_skips_locked_and_readonly() {
        let guard = MasterTestDirGuard::new("apply_tpl_dotx");
        let dir = guard.path();

        let tpl_path = dir.join("Corporate.dotx");
        let dotx_bytes = build_custom_dotx_bytes("Facet", "224466", "BrandAccent", 11906, 16838);
        std::fs::write(&tpl_path, &dotx_bytes).unwrap();

        let ch1_path = dir.join("ch1_unlocked.docx");
        let ch2_path = dir.join("ch2_locked.docx");
        let ch3_path = dir.join("ch3_readonly.docx");
        write_headed_chapter_docx(&ch1_path, "Chapter 1", &["Unlocked body."]);
        write_headed_chapter_docx(&ch2_path, "Chapter 2", &["Locked body."]);
        write_headed_chapter_docx(&ch3_path, "Chapter 3", &["Readonly body."]);

        let ch2_orig_bytes = std::fs::read(&ch2_path).unwrap();
        let ch3_orig_bytes = std::fs::read(&ch3_path).unwrap();
        let mut perms = std::fs::metadata(&ch3_path).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&ch3_path, perms).unwrap();

        let mut session = new_confined_master_session(dir);
        let master_path = dir.join("master.docx");
        exec(
            &mut session,
            "file.saveAs",
            json!({ "path": master_path.to_string_lossy() }),
        )
        .unwrap();

        assert!(
            !session
                .can_execute(&rocx_contracts::CommandId::new("master.applyTemplateToAll").unwrap())
                .enabled,
            "command must be disabled before inserting subdocuments"
        );

        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "ch1_unlocked.docx" }),
        )
        .unwrap();
        let ins2 = exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "ch2_locked.docx" }),
        )
        .unwrap();
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "ch3_readonly.docx" }),
        )
        .unwrap();
        let ch2_rel = ins2.data["relId"].as_str().unwrap().to_owned();
        exec(
            &mut session,
            "master.setSubDocumentLock",
            json!({ "relId": ch2_rel, "locked": true }),
        )
        .unwrap();

        assert!(
            session
                .can_execute(&rocx_contracts::CommandId::new("master.applyTemplateToAll").unwrap())
                .enabled
        );

        let res = exec(
            &mut session,
            "master.applyTemplateToAll",
            json!({
                "templatePath": tpl_path.to_string_lossy(),
                "overwriteExistingStyles": true,
                "copyTheme": true,
                "applyPageSetup": true,
                "attachTemplate": true,
                "updateStylesOnOpen": true,
                "applyToMaster": true,
            }),
        )
        .expect("applyTemplateToAll should succeed");

        assert_eq!(res.data["masterUpdated"], json!(true));
        assert_eq!(res.data["updatedSubdocs"], json!(["ch1_unlocked.docx"]));
        assert_eq!(
            res.data["skippedLocked"],
            json!(["ch2_locked.docx", "ch3_readonly.docx"])
        );
        assert_eq!(res.data["failedSubdocs"], json!([]));
        assert!(res.data["stylesImported"].as_u64().unwrap_or(0) >= 1);
        assert!(res.data["stylesUpdated"].as_u64().unwrap_or(0) >= 1);

        // Master updated in session & <w:subDoc> links preserved.
        assert_eq!(
            style_color_val(session.package(), "Heading1").as_deref(),
            Some("224466")
        );
        assert!(rocx_store::get_style(session.package(), "BrandAccent").is_some());
        assert_eq!(
            rocx_layout::ThemeCatalog::from_package(session.package())
                .resolve_color("accent1"),
            rocx_layout::RgbColor::from_hex("90C226")
        );
        assert_eq!(
            package_pg_sz(session.package()),
            Some(("11906".to_owned(), "16838".to_owned()))
        );
        assert!(package_settings_has_child(
            session.package(),
            "attachedTemplate"
        ));
        assert!(package_settings_has_child(
            session.package(),
            "updateStylesOnOpen"
        ));
        assert_eq!(rocx_store::list_master_subdocs(session.package()).len(), 3);

        // Unlocked ch1 on disk updated with styles, theme, pgSz, attachedTemplate, updateStylesOnOpen.
        let ch1_bytes = std::fs::read(&ch1_path).unwrap();
        let (ch1_pkg, _) =
            OoxmlPackage::from_bytes(&ch1_bytes, &ResourceLimits::default()).unwrap();
        assert_eq!(
            style_color_val(&ch1_pkg, "Heading1").as_deref(),
            Some("224466")
        );
        assert!(rocx_store::get_style(&ch1_pkg, "BrandAccent").is_some());
        assert_eq!(
            rocx_layout::ThemeCatalog::from_package(&ch1_pkg).resolve_color("accent1"),
            rocx_layout::RgbColor::from_hex("90C226")
        );
        assert_eq!(
            package_pg_sz(&ch1_pkg),
            Some(("11906".to_owned(), "16838".to_owned()))
        );
        assert!(package_settings_has_child(&ch1_pkg, "attachedTemplate"));
        assert!(package_settings_has_child(&ch1_pkg, "updateStylesOnOpen"));

        // Locked and OS read-only subdocs remain byte-for-byte untouched on disk.
        assert_eq!(std::fs::read(&ch2_path).unwrap(), ch2_orig_bytes);
        assert_eq!(std::fs::read(&ch3_path).unwrap(), ch3_orig_bytes);
    }

    #[test]
    fn master_apply_template_to_all_sync_from_master_does_not_modify_master_or_attach_template() {
        let guard = MasterTestDirGuard::new("sync_from_master");
        let dir = guard.path();
        let ch1_path = dir.join("ch1.docx");
        write_headed_chapter_docx(&ch1_path, "Chapter 1", &["Chapter body."]);

        let mut session = new_confined_master_session(dir);
        let master_path = dir.join("master.docx");
        exec(
            &mut session,
            "file.saveAs",
            json!({ "path": master_path.to_string_lossy() }),
        )
        .unwrap();

        exec(&mut session, "design.applyTheme", json!({ "theme": "Integral" })).unwrap();
        exec(
            &mut session,
            "style.modify",
            json!({
                "styleId": "Heading1",
                "rPr": [{ "local_name": "color", "attributes": { "val": "AA1122" } }]
            }),
        )
        .unwrap();
        exec(
            &mut session,
            "style.create",
            json!({
                "styleId": "MasterSyncStyle",
                "name": "MasterSyncStyle",
                "kind": "paragraph",
                "rPr": [{ "local_name": "color", "attributes": { "val": "AA1122" } }]
            }),
        )
        .unwrap();
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "ch1.docx" }),
        )
        .unwrap();

        let rev_before = session.snapshot().revision;
        let res = exec(
            &mut session,
            "master.applyTemplateToAll",
            json!({ "attachTemplate": true }),
        )
        .expect("sync from master should succeed");

        assert_eq!(res.data["masterUpdated"], json!(false));
        assert_eq!(res.data["updatedSubdocs"], json!(["ch1.docx"]));
        assert_eq!(session.snapshot().revision, rev_before);
        assert!(!package_settings_has_child(
            session.package(),
            "attachedTemplate"
        ));

        let ch1_bytes = std::fs::read(&ch1_path).unwrap();
        let (ch1_pkg, _) =
            OoxmlPackage::from_bytes(&ch1_bytes, &ResourceLimits::default()).unwrap();
        assert_eq!(
            style_color_val(&ch1_pkg, "Heading1").as_deref(),
            Some("AA1122")
        );
        assert!(rocx_store::get_style(&ch1_pkg, "MasterSyncStyle").is_some());
        assert_eq!(
            rocx_layout::ThemeCatalog::from_package(&ch1_pkg).resolve_color("accent1"),
            rocx_layout::RgbColor::from_hex("1CADE4")
        );
        assert!(!package_settings_has_child(&ch1_pkg, "attachedTemplate"));
    }

    #[test]
    fn master_apply_template_to_all_expanded_preserves_subdocs_comments_and_tracked_changes() {
        let guard = MasterTestDirGuard::new("apply_tpl_expanded");
        let dir = guard.path();

        let tpl_path = dir.join("CorpExpanded.dotx");
        let dotx_bytes = build_custom_dotx_bytes("Facet", "336699", "ExpandedAccent", 11906, 16838);
        std::fs::write(&tpl_path, &dotx_bytes).unwrap();

        // Build ch1 with a comment and a tracked insertion (<w:ins>), with track_revisions disabled
        // afterwards so the package remains writable by master commands.
        let ch1_path = dir.join("ch1.docx");
        let ch2_path = dir.join("ch2.docx");
        {
            let pkg = rocx_store::new_document_from_template(
                &rocx_store::embedded_default_normal_dotx(),
                None,
                true,
            )
            .unwrap();
            let mut s =
                EditorSession::from_package(pkg, None, crate::SessionConfig::default()).unwrap();
            exec(&mut s, "edit.insertText", json!({ "text": "Tracked base text" })).unwrap();
            let p_id = super::super::outline::find_body_element(s.package())
                .unwrap()
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("p"))
                .unwrap()
                .id;
            move_caret_to_para(&mut s, p_id, 0);
            exec(
                &mut s,
                "comment.create",
                json!({ "text": "Review note" }),
            )
            .unwrap();
            exec(&mut s, "review.toggleTrackChanges", json!({ "enabled": true })).unwrap();
            move_caret_to_para(&mut s, p_id, 7);
            exec(&mut s, "edit.insertText", json!({ "text": "INSERTED " })).unwrap();
            exec(&mut s, "review.toggleTrackChanges", json!({ "enabled": false })).unwrap();
            std::fs::write(&ch1_path, s.package().to_bytes().unwrap()).unwrap();
        }
        write_headed_chapter_docx(&ch2_path, "Chapter 2", &["Second chapter"]);

        let mut session = new_confined_master_session(dir);
        let master_path = dir.join("master.docx");
        exec(
            &mut session,
            "file.saveAs",
            json!({ "path": master_path.to_string_lossy() }),
        )
        .unwrap();
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "ch1.docx" }),
        )
        .unwrap();
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "ch2.docx" }),
        )
        .unwrap();
        exec(&mut session, "master.expandSubDocuments", json!({})).unwrap();
        assert!(session.is_master_expanded());

        // Make ch1 dirty in expanded view before applying the template.
        let ch1_para_id = session.master_expansion_state().entries[0].owned_block_ids[0];
        move_caret_to_para(&mut session, ch1_para_id, 0);
        exec(&mut session, "edit.insertText", json!({ "text": "DIRTY " })).unwrap();
        assert!(session.master_expansion_state().entries[0].dirty);

        let res = exec(
            &mut session,
            "master.applyTemplateToAll",
            json!({
                "templatePath": tpl_path.to_string_lossy(),
                "updateStylesOnOpen": true,
            }),
        )
        .expect("applyTemplateToAll in expanded mode should succeed");
        assert_eq!(res.data["masterUpdated"], json!(true));
        assert_eq!(
            res.data["updatedSubdocs"],
            json!(["ch1.docx", "ch2.docx"])
        );
        assert!(session.is_master_expanded());
        assert!(session.master_expansion_state().entries[0].dirty);

        // Collapse with saveChanges: true and verify updated template survived in both Master and dirty ch1!
        exec(
            &mut session,
            "master.collapseSubDocuments",
            json!({ "saveChanges": true }),
        )
        .unwrap();
        assert!(!session.is_master_expanded());
        assert_eq!(rocx_store::list_master_subdocs(session.package()).len(), 2);
        assert_eq!(
            style_color_val(session.package(), "Heading1").as_deref(),
            Some("336699")
        );
        assert!(package_settings_has_child(
            session.package(),
            "attachedTemplate"
        ));

        let ch1_disk_bytes = std::fs::read(&ch1_path).unwrap();
        let (ch1_disk_pkg, _) =
            OoxmlPackage::from_bytes(&ch1_disk_bytes, &ResourceLimits::default()).unwrap();
        assert_eq!(
            style_color_val(&ch1_disk_pkg, "Heading1").as_deref(),
            Some("336699")
        );
        assert!(rocx_store::get_style(&ch1_disk_pkg, "ExpandedAccent").is_some());
        assert_eq!(
            rocx_layout::ThemeCatalog::from_package(&ch1_disk_pkg).resolve_color("accent1"),
            rocx_layout::RgbColor::from_hex("90C226")
        );
        assert!(package_settings_has_child(&ch1_disk_pkg, "attachedTemplate"));
        assert!(package_settings_has_child(
            &ch1_disk_pkg,
            "updateStylesOnOpen"
        ));
        let ch1_main_xml =
            String::from_utf8(rocx_store::serialize_ooxml_part(ch1_disk_pkg.main_part()).unwrap())
                .unwrap();
        assert!(ch1_main_xml.contains("DIRTY "));
        assert!(ch1_main_xml.contains("<w:ins"));
        assert!(
            ch1_disk_pkg
                .part(&rocx_contracts::PartId::new("word/comments.xml").unwrap())
                .is_some()
        );
    }

    #[test]
    fn master_apply_template_to_all_rejects_sandbox_escapes_bad_params_and_protected_subdocs() {
        let guard = MasterTestDirGuard::new("apply_tpl_errors");
        let dir = guard.path();
        let outside_dir = temp_master_dir("apply_tpl_outside");
        let outside_tpl = outside_dir.join("Outside.dotx");
        let outside_sub = outside_dir.join("outside_sub.docx");
        std::fs::write(
            &outside_tpl,
            build_custom_dotx_bytes("Facet", "224466", "OutsideStyle", 11906, 16838),
        )
        .unwrap();
        write_headed_chapter_docx(&outside_sub, "Outside", &["Untouched"]);
        let outside_sub_orig = std::fs::read(&outside_sub).unwrap();

        let txt_path = dir.join("not_a_template.txt");
        std::fs::write(&txt_path, b"plain text").unwrap();

        let protected_sub = dir.join("protected.docx");
        {
            let pkg = rocx_store::new_document_from_template(
                &rocx_store::embedded_default_normal_dotx(),
                None,
                true,
            )
            .unwrap();
            let mut s =
                EditorSession::from_package(pkg, None, crate::SessionConfig::default()).unwrap();
            exec(
                &mut s,
                "review.setDocumentProtection",
                json!({ "edit": "readOnly", "enforcement": true }),
            )
            .unwrap();
            std::fs::write(&protected_sub, s.package().to_bytes().unwrap()).unwrap();
        }
        let protected_orig = std::fs::read(&protected_sub).unwrap();

        let tpl_path = dir.join("Valid.dotx");
        std::fs::write(
            &tpl_path,
            build_custom_dotx_bytes("Facet", "224466", "ValidAccent", 11906, 16838),
        )
        .unwrap();

        let mut session = new_confined_master_session(dir);
        let master_path = dir.join("master.docx");
        exec(
            &mut session,
            "file.saveAs",
            json!({ "path": master_path.to_string_lossy() }),
        )
        .unwrap();

        // Reject when no subdocuments exist.
        assert!(exec(&mut session, "master.applyTemplateToAll", json!({})).is_err());

        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": outside_sub.to_string_lossy() }),
        )
        .unwrap();
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "missing.docx" }),
        )
        .unwrap();
        exec(
            &mut session,
            "master.insertSubDocument",
            json!({ "targetPath": "protected.docx" }),
        )
        .unwrap();

        // Reject unknown key and empty templatePath.
        assert!(matches!(
            exec(
                &mut session,
                "master.applyTemplateToAll",
                json!({ "bogusKey": true })
            )
            .unwrap_err(),
            CommandError::BadRequest(_)
        ));
        assert!(matches!(
            exec(
                &mut session,
                "master.applyTemplateToAll",
                json!({ "templatePath": "   " })
            )
            .unwrap_err(),
            CommandError::BadRequest(_)
        ));

        // Reject out-of-sandbox templatePath.
        assert!(matches!(
            exec(
                &mut session,
                "master.applyTemplateToAll",
                json!({ "templatePath": outside_tpl.to_string_lossy() })
            )
            .unwrap_err(),
            CommandError::SandboxViolation(_)
        ));

        // Reject non-OOXML templatePath.
        assert!(matches!(
            exec(
                &mut session,
                "master.applyTemplateToAll",
                json!({ "templatePath": txt_path.to_string_lossy() })
            )
            .unwrap_err(),
            CommandError::BadRequest(_)
        ));

        // Valid templatePath reports out-of-sandbox & missing subdocs in failedSubdocs,
        // protected subdoc in skippedLocked, and leaves outside & protected files untouched.
        let res = exec(
            &mut session,
            "master.applyTemplateToAll",
            json!({ "templatePath": tpl_path.to_string_lossy() }),
        )
        .unwrap();
        assert_eq!(res.data["updatedSubdocs"], json!([]));
        assert_eq!(res.data["skippedLocked"], json!(["protected.docx"]));
        let failed = res.data["failedSubdocs"].as_array().unwrap();
        assert_eq!(failed.len(), 2);
        assert_eq!(std::fs::read(&outside_sub).unwrap(), outside_sub_orig);
        assert_eq!(std::fs::read(&protected_sub).unwrap(), protected_orig);

        let _ = std::fs::remove_dir_all(&outside_dir);
    }

    #[test]
    fn chart_commands_mutate_re_evaluate_layout_and_roundtrip_undo_redo() {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_CHART,
            REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_PACKAGE, REL_TYPE_SETTINGS, REL_TYPE_STYLES,
            WML_NS, write_zip_deterministic,
        };

        const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
        const C_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
        const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:c="{C_NS}">
  <w:body>
    <w:p><w:r><w:drawing><wp:inline><wp:extent cx="4572000" cy="3048000"/><wp:docPr id="1" name="Chart 1"/><a:graphic><a:graphicData uri="{C_NS}"><c:chart r:id="rIdChart"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
  </w:body>
</w:document>"#
        );
        let chart_xml = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}" xmlns:a="{A_NS}" xmlns:r="{R_NS}">
  <c:chart>
    <c:title><c:tx><c:rich><a:bodyPr/><a:lstStyle/><a:p><a:r><a:t>Old</a:t></a:r></a:p></c:rich></c:tx></c:title>
    <c:plotArea>
      <c:barChart><c:barDir val="col"/><c:grouping val="clustered"/>
        <c:ser><c:idx val="0"/><c:order val="0"/>
          <c:tx><c:strRef><c:strCache><c:ptCount val="1"/><c:pt idx="0"><c:v>S1</c:v></c:pt></c:strCache></c:strRef></c:tx>
          <c:cat><c:strRef><c:strCache><c:ptCount val="2"/><c:pt idx="0"><c:v>A</c:v></c:pt><c:pt idx="1"><c:v>B</c:v></c:pt></c:strCache></c:strRef></c:cat>
          <c:val><c:numRef><c:numCache><c:ptCount val="2"/><c:pt idx="0"><c:v>10</c:v></c:pt><c:pt idx="1"><c:v>20</c:v></c:pt></c:numCache></c:numRef></c:val>
        </c:ser>
        <c:axId val="1"/><c:axId val="2"/>
      </c:barChart>
      <c:catAx><c:axId val="1"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="b"/><c:crossAx val="2"/></c:catAx>
      <c:valAx><c:axId val="2"/><c:scaling><c:orientation val="minMax"/></c:scaling><c:delete val="0"/><c:axPos val="l"/><c:majorGridlines/><c:crossAx val="1"/></c:valAx>
    </c:plotArea>
    <c:legend><c:legendPos val="b"/></c:legend>
  </c:chart>
  <c:externalData r:id="rIdXlsx"/>
</c:chartSpace>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="xlsx" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdChart" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/></Relationships>"#
        );
        let chart_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdXlsx" Type="{REL_TYPE_PACKAGE}" Target="../embeddings/data1.xlsx"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".into(), ct.as_bytes()),
            ("_rels/.rels".into(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
            ("word/charts/_rels/chart1.xml.rels".into(), chart_rels.as_bytes()),
            ("word/document.xml".into(), doc_xml.as_bytes()),
            ("word/styles.xml".into(), format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes()),
            ("word/settings.xml".into(), format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes()),
            ("word/charts/chart1.xml".into(), chart_xml.as_bytes()),
            ("word/embeddings/data1.xlsx".into(), b"PK\x03\x04stub"),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let drawing_id = *session
            .store()
            .open_story(&rocx_store::StoryScope::Body)
            .expect("body story")
            .index()
            .drawings()
            .first()
            .expect("drawing");
        let did = drawing_id.0;
        let layout_before = session.ensure_layout_arc().expect("initial layout cache");

        exec(&mut session, "chart.setTitle", json!({ "drawingId": did, "title": "Forecast" }))
            .expect("chart.setTitle");
        exec(
            &mut session,
            "chart.setLegend",
            json!({ "drawingId": did, "visible": true, "pos": "t" }),
        )
        .expect("chart.setLegend");
        exec(
            &mut session,
            "chart.setAxisBounds",
            json!({ "drawingId": did, "target": "primaryValue", "min": 0, "max": 100, "reversed": true, "title": "USD" }),
        )
        .expect("chart.setAxisBounds");
        exec(
            &mut session,
            "chart.updateSeries",
            json!({ "drawingId": did, "seriesIndex": 0, "name": "Actual", "categories": ["X", "Y", "Z"], "values": [15, 45, 90] }),
        )
        .expect("chart.updateSeries");
        exec(&mut session, "chart.setType", json!({ "drawingId": did, "type": "doughnut" }))
            .expect("chart.setType");

        let inspected = exec(&mut session, "chart.inspect", json!({ "drawingId": did }))
            .expect("chart.inspect");
        assert_eq!(inspected.data["title"].as_str(), Some("Forecast"));
        assert_eq!(inspected.data["plotKind"].as_str(), Some("doughnut"));
        assert_eq!(inspected.data["hasExternalData"].as_bool(), Some(false));
        assert_eq!(inspected.data["series"][0]["values"], json!([15.0, 45.0, 90.0]));

        // Live EditorSession layout cache is invalidated and re-evaluates cleanly.
        let layout_after = session.ensure_layout_arc().expect("invalidated layout");
        assert!(!std::sync::Arc::ptr_eq(&layout_before, &layout_after));
        let has_shape_title = |doc: &rocx_layout::DocumentLayout, expected: &str| {
            let rocx_layout::BlockBox::Paragraph(p) = &doc.pages[0].columns[0].blocks[0] else {
                return false;
            };
            p.lines[0].spacers.iter().any(|sp| match &sp.kind {
                rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) => db
                    .diagram_shapes
                    .iter()
                    .any(|s| s.runs.iter().any(|r| r.synthetic_text() == Some(expected))),
                _ => false,
            })
        };
        assert!(has_shape_title(&layout_after, "Forecast"));

        // Undo restores externalData, original type, and live session cache.
        for _ in 0..5 {
            exec(&mut session, "edit.undo", json!({})).expect("undo");
        }
        let restored = exec(&mut session, "chart.inspect", json!({ "drawingId": did }))
            .expect("chart.inspect restored");
        assert_eq!(restored.data["title"].as_str(), Some("Old"));
        assert_eq!(restored.data["plotKind"].as_str(), Some("col"));
        assert_eq!(restored.data["hasExternalData"].as_bool(), Some(true));
        let layout_restored = session.ensure_layout_arc().expect("restored layout");
        assert!(!std::sync::Arc::ptr_eq(&layout_after, &layout_restored));
        assert!(has_shape_title(&layout_restored, "Old"));
    }

    #[test]
    fn chart_commands_resolve_header_story_chart_from_body_selection() {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_CHART,
            REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
            write_zip_deterministic,
        };

        const A_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";
        const C_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
        const R_NS: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        const WP_NS: &str = "http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing";

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{R_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rIdHdr"/><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>"#
        );
        let hdr_xml = format!(
            r#"<w:hdr xmlns:w="{WML_NS}" xmlns:r="{R_NS}" xmlns:wp="{WP_NS}" xmlns:a="{A_NS}" xmlns:c="{C_NS}"><w:p><w:r><w:drawing><wp:inline><wp:extent cx="3000000" cy="1800000"/><a:graphic><a:graphicData uri="{C_NS}"><c:chart r:id="rIdHdrChart"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p></w:hdr>"#
        );
        let chart_xml = format!(
            r#"<c:chartSpace xmlns:c="{C_NS}"><c:chart><c:title><c:tx><c:v>HeaderTitle</c:v></c:tx></c:title><c:plotArea><c:barChart><c:barDir val="col"/><c:ser><c:idx val="0"/><c:order val="0"/><c:val><c:numLit><c:ptCount val="2"/><c:pt idx="0"><c:v>4</c:v></c:pt><c:pt idx="1"><c:v>9</c:v></c:pt></c:numLit></c:val></c:ser><c:axId val="1"/><c:axId val="2"/></c:barChart><c:catAx><c:axId val="1"/><c:scaling/><c:axPos val="b"/></c:catAx><c:valAx><c:axId val="2"/><c:scaling/><c:axPos val="l"/></c:valAx></c:plotArea></c:chart></c:chartSpace>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/header1.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/charts/chart1.xml" ContentType="application/vnd.openxmlformats-officedocument.drawingml.chart+xml"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdStyles" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rIdSettings" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rIdHdr" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
        );
        let hdr_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rIdHdrChart" Type="{REL_TYPE_CHART}" Target="charts/chart1.xml"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".into(), ct.as_bytes()),
            ("_rels/.rels".into(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
            ("word/_rels/header1.xml.rels".into(), hdr_rels.as_bytes()),
            ("word/document.xml".into(), doc_xml.as_bytes()),
            ("word/header1.xml".into(), hdr_xml.as_bytes()),
            ("word/styles.xml".into(), format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes()),
            ("word/settings.xml".into(), format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes()),
            ("word/charts/chart1.xml".into(), chart_xml.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        assert_eq!(*session.selection().story(), StoryScope::Body);
        let hdr_did = *session
            .store_mut()
            .story_store(StoryScope::HeaderFooter {
                rel_id: "rIdHdr".to_owned(),
            })
            .expect("header story")
            .index()
            .drawings()
            .first()
            .expect("header drawing");
        let did = hdr_did.0;
        let insp = exec(&mut session, "chart.inspect", json!({ "drawingId": did })).expect("inspect hdr");
        assert_eq!(insp.data["title"].as_str(), Some("HeaderTitle"));
        exec(&mut session, "chart.setTitle", json!({ "drawingId": did, "title": "UpdatedHdr" }))
            .expect("setTitle hdr");
        let insp2 = exec(&mut session, "chart.inspect", json!({ "drawingId": did })).expect("inspect hdr 2");
        assert_eq!(insp2.data["title"].as_str(), Some("UpdatedHdr"));
    }

    #[test]
    fn insert_legacy_form_field_and_repeating_section_commands_dispatch_and_undo() {
        use rocx_contracts::ResourceLimits;
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_SETTINGS, REL_TYPE_STYLES, W15_NS, WML_NS, serialize_ooxml_part,
            write_zip_deterministic,
        };

        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:w15="{W15_NS}">
                <w:body>
                    <w:p><w:r><w:t>Lead</w:t></w:r></w:p>
                    <w:sdt>
                        <w:sdtPr><w15:repeatingSection><w15:sectionTitle w15:val="Row"/></w15:repeatingSection></w:sdtPr>
                        <w:sdtContent>
                            <w:sdt>
                                <w:sdtPr><w15:repeatingSectionItem/></w:sdtPr>
                                <w:sdtContent><w:p><w:r><w:t>First</w:t></w:r></w:p></w:sdtContent>
                            </w:sdt>
                        </w:sdtContent>
                    </w:sdt>
                </w:body>
            </w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".into(), ct.as_bytes()),
            ("_rels/.rels".into(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".into(), doc_rels.as_bytes()),
            ("word/document.xml".into(), doc_xml.as_bytes()),
            ("word/styles.xml".into(), format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#).as_bytes()),
            ("word/settings.xml".into(), format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#).as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut s = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();

        exec(
            &mut s,
            "insert.legacyFormField",
            json!({ "kind": "text", "name": "F1", "defaultText": "Val" }),
        )
        .expect("insert legacy text");
        exec(
            &mut s,
            "insert.legacyFormField",
            json!({ "kind": "checkbox", "checked": true }),
        )
        .expect("insert legacy checkbox");
        exec(
            &mut s,
            "insert.legacyFormField",
            json!({ "kind": "dropdown", "entries": ["A", "B"], "selectedIndex": 1 }),
        )
        .expect("insert legacy dropdown");
        assert!(matches!(
            exec(&mut s, "insert.legacyFormField", json!({ "kind": "unknown" })),
            Err(CommandError::BadRequest(_))
        ));
        assert!(matches!(
            exec(
                &mut s,
                "insert.legacyFormField",
                json!({ "kind": "text", "maxLength": -5 })
            ),
            Err(CommandError::BadRequest(_))
        ));
        assert!(matches!(
            exec(
                &mut s,
                "insert.legacyFormField",
                json!({ "kind": "checkbox", "sizeHalfPt": 99999 })
            ),
            Err(CommandError::BadRequest(_))
        ));
        assert!(matches!(
            exec(
                &mut s,
                "insert.legacyFormField",
                json!({ "kind": "dropdown", "entries": ["A"], "selectedIndex": -1 })
            ),
            Err(CommandError::BadRequest(_))
        ));

        let xml = String::from_utf8(serialize_ooxml_part(s.package().main_part()).unwrap()).unwrap();
        assert!(xml.contains("FORMTEXT"));
        assert!(xml.contains("FORMCHECKBOX"));
        assert!(xml.contains("FORMDROPDOWN"));

        exec(
            &mut s,
            "insert.contentControl",
            json!({ "kind": "group" }),
        )
        .expect("insert group SDT");
        exec(
            &mut s,
            "insert.contentControl",
            json!({ "kind": "docPartObj", "gallery": "Headers", "unique": true }),
        )
        .expect("insert docPartObj SDT");

        let listed = exec(&mut s, "form.listControls", json!({})).expect("list controls");
        let arr = listed.data["controls"].as_array().unwrap();
        let dp_obj = arr.iter().find(|c| c["kind"] == "docPartObj").unwrap();
        assert_eq!(dp_obj["gallery"].as_str(), Some("Headers"));
        assert_eq!(dp_obj["unique"].as_bool(), Some(true));
        let rep_sec = arr.iter().find(|c| c["kind"] == "repeatingSection").unwrap();
        assert_eq!(rep_sec["sectionTitle"].as_str(), Some("Row"));
        assert_eq!(rep_sec["allowInsertDelete"].as_bool(), Some(true));
        let section_id = rep_sec["sdtId"].as_u64().unwrap();
        exec(
            &mut s,
            "form.insertRepeatingSectionItem",
            json!({ "sdtId": section_id }),
        )
        .expect("insert repeating section item");

        let listed2 = exec(&mut s, "form.listControls", json!({})).unwrap();
        let item_ids: Vec<u64> = listed2.data["controls"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["kind"] == "repeatingSectionItem")
            .filter_map(|c| c["sdtId"].as_u64())
            .collect();
        assert_eq!(item_ids.len(), 2);

        exec(
            &mut s,
            "form.duplicateRepeatingSectionItem",
            json!({ "sdtId": item_ids[0], "insertAfter": true }),
        )
        .expect("duplicate repeating item");
        exec(
            &mut s,
            "form.reorderRepeatingSectionItem",
            json!({ "sdtId": item_ids[0], "targetIndex": 2 }),
        )
        .expect("reorder repeating item");
        exec(
            &mut s,
            "form.removeRepeatingSectionItem",
            json!({ "sdtId": item_ids[1] }),
        )
        .expect("remove repeating item");
    }
}
