//! Document lifecycle (`file.*`), Call 2 template trust, Call 4 lossy Save As, and viewport commands.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rocx_contracts::{
    DocumentCoreProperties, DocumentCustomProperty, DocumentViewMode, DuplexMode, EditorMode,
    GridConfig, MarkupViewMode, PageSpreadMode, PrintColorMode, PrintCommentsMode,
    PrintPreviewGrid, SplitViewMode, TemplateTargetPolicy, UiScale, UiThemePreference,
    validate_custom_properties_list,
};
use rocx_i18n::{Locale, TextDirection};
use rocx_io::{FormatId, ImportOptions, IoError, TemplateOpenMode};
use rocx_print::{
    BookletBinding, ImpositionMode, NUpCount, NUpOrder, OsPrinterDiscovery, PrintJobConfig,
    PrintParity, PrintPipelineConfig, PrinterCapabilityInfo, PrinterDiscoveryProvider,
    booklet_sheet_pairs, build_print_plan, validate_printer_identifier,
};
use rocx_review::TrackedAuthoringEngine;
use rocx_store::{
    DocumentProtectionEdit, LifecycleOp, OoxmlPackage, PackageKind, StoreRejection, StoryScope,
    StyleOp, TemplateUpdateOutcome, TemplatesConfig, TransactionOptions, TreeDocOp,
    apply_attached_template_on_open, inspect_attached_template,
    load_or_default_normal_template_for_lang, new_document_from_template, read_core_properties,
    read_custom_properties, read_document_protection, read_first_section_page_number_start,
    read_tracking_settings,
};
use serde_json::{Value, json};

use super::formatting::is_xml_safe;
use super::{
    CanExecuteState, RegisteredCommand, enabled_state, localized_disabled, localized_reason,
    obj_or_empty, opt_bool, opt_f64, opt_str, opt_u32, parse_double_opt_str, read_bounded_file,
    register_cmd, reject_unknown_keys, req_f64, req_str, resolve_read_dir_str, resolve_read_str,
    resolve_write_str,
};
use crate::error::CommandError;
use crate::limits::{MAX_ZOOM, MIN_ZOOM};
use crate::sandbox::{PathSandbox, write_atomic_bytes};
use crate::session::{ChromeMode, EditorSession};

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "file.newBlank",
        false,
        false,
        can_always,
        exec_new_blank,
    );
    register_cmd(
        entries,
        "file.newFromTemplate",
        false,
        false,
        can_always,
        exec_new_from_template,
    );
    register_cmd(entries, "file.open", false, false, can_always, exec_open);
    register_cmd(entries, "file.save", false, false, can_always, exec_save);
    register_cmd(
        entries,
        "file.saveAs",
        false,
        false,
        can_always,
        exec_save_as,
    );
    register_cmd(
        entries,
        "file.export",
        false,
        false,
        can_always,
        exec_export,
    );
    register_cmd(
        entries,
        "file.inspectExportLoss",
        false,
        false,
        can_always,
        exec_inspect_export_loss,
    );
    register_cmd(
        entries,
        "print.listPrinters",
        false,
        false,
        can_always,
        exec_print_list_printers,
    );
    register_cmd(
        entries,
        "print.planJob",
        false,
        false,
        can_always,
        exec_print_plan_job,
    );
    register_cmd(
        entries,
        "file.setLocale",
        false,
        false,
        can_always,
        exec_set_locale,
    );
    register_cmd(
        entries,
        "file.updateAttachedTemplate",
        true,
        true,
        can_always,
        exec_update_attached_template,
    );

    register_cmd(
        entries,
        "view.chrome_mode",
        false,
        false,
        can_always,
        exec_view_chrome_mode,
    );
    register_cmd(
        entries,
        "view.direction",
        false,
        false,
        can_always,
        exec_view_direction,
    );
    register_cmd(
        entries,
        "view.zoom_in",
        false,
        false,
        can_always,
        exec_view_zoom_in,
    );
    register_cmd(
        entries,
        "view.zoom_out",
        false,
        false,
        can_always,
        exec_view_zoom_out,
    );
    register_cmd(
        entries,
        "view.set_zoom",
        false,
        false,
        can_always,
        exec_view_set_zoom,
    );
    register_cmd(
        entries,
        "view.zoom_fit_width",
        false,
        false,
        can_always,
        exec_view_zoom_fit_width,
    );
    register_cmd(
        entries,
        "view.zoom_fit_page",
        false,
        false,
        can_always,
        exec_view_zoom_fit_page,
    );
    register_cmd(
        entries,
        "view.zoom_optimal",
        false,
        false,
        can_always,
        exec_view_zoom_optimal,
    );
    register_cmd(
        entries,
        "view.set_locale",
        false,
        false,
        can_always,
        exec_set_locale,
    );
    register_cmd(
        entries,
        "view.setViewMode",
        false,
        false,
        can_always,
        exec_view_set_view_mode,
    );
    register_cmd(
        entries,
        "view.setEditorMode",
        false,
        false,
        can_always,
        exec_view_set_editor_mode,
    );
    register_cmd(
        entries,
        "view.setPageSpread",
        false,
        false,
        can_always,
        exec_view_set_page_spread,
    );
    register_cmd(
        entries,
        "view.toggleHideWhitespace",
        false,
        false,
        can_toggle_hide_whitespace,
        exec_view_toggle_hide_whitespace,
    );
    register_cmd(
        entries,
        "view.toggleFullScreen",
        false,
        false,
        can_toggle_full_screen,
        exec_view_toggle_full_screen,
    );
    register_cmd(
        entries,
        "view.toggleSplitView",
        false,
        false,
        can_toggle_split_view,
        exec_view_toggle_split_view,
    );
    register_cmd(
        entries,
        "view.toggleSplitSideBySide",
        false,
        false,
        can_toggle_split_side_by_side,
        exec_view_toggle_split_side_by_side,
    );
    register_cmd(
        entries,
        "view.setSplitRatio",
        false,
        false,
        can_always,
        exec_view_set_split_ratio,
    );
    register_cmd(
        entries,
        "view.setPrintPreviewGrid",
        false,
        false,
        can_always,
        exec_view_set_print_preview_grid,
    );
    register_cmd(
        entries,
        "view.printPreview",
        false,
        false,
        can_view_print_preview,
        exec_view_print_preview,
    );
    register_cmd(
        entries,
        "view.setTheme",
        false,
        false,
        can_always,
        exec_view_set_theme,
    );
    register_cmd(
        entries,
        "view.toggleDarkCanvas",
        false,
        false,
        can_toggle_dark_canvas,
        exec_view_toggle_dark_canvas,
    );
    register_cmd(
        entries,
        "view.toggleGridlines",
        false,
        false,
        can_toggle_gridlines,
        exec_view_toggle_gridlines,
    );
    register_cmd(
        entries,
        "view.toggleSnapToGrid",
        false,
        false,
        can_toggle_snap_to_grid,
        exec_view_toggle_snap_to_grid,
    );
    register_cmd(
        entries,
        "view.toggleBaselineGrid",
        false,
        false,
        can_toggle_baseline_grid,
        exec_view_toggle_baseline_grid,
    );
    register_cmd(
        entries,
        "view.toggleBoundaries",
        false,
        false,
        can_toggle_boundaries,
        exec_view_toggle_boundaries,
    );
    register_cmd(
        entries,
        "view.setGridConfig",
        false,
        false,
        can_always,
        exec_view_set_grid_config,
    );
    register_cmd(
        entries,
        "view.setUiScale",
        false,
        false,
        can_always,
        exec_view_set_ui_scale,
    );
    register_cmd(
        entries,
        "view.toggleStyleSpotlight",
        false,
        false,
        can_toggle_style_spotlight,
        exec_view_toggle_style_spotlight,
    );
    register_cmd(
        entries,
        "view.toggleLanguageTags",
        false,
        false,
        can_toggle_language_tags,
        exec_view_toggle_language_tags,
    );
    register_cmd(
        entries,
        "view.toggleRibbonCollapsed",
        false,
        false,
        can_toggle_ribbon_collapsed,
        exec_view_toggle_ribbon_collapsed,
    );
    register_cmd(
        entries,
        "doc.setProperties",
        true,
        true,
        can_set_properties,
        exec_doc_set_properties,
    );
    register_cmd(
        entries,
        "doc.setDefaultTabStop",
        true,
        true,
        can_set_properties,
        exec_doc_set_default_tab_stop,
    );
}

fn can_always(_session: &EditorSession) -> super::CanExecuteState {
    enabled_state(false)
}

fn exec_new_blank(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    session.replace_loaded_document(
        OoxmlPackage::new_blank(),
        None,
        None,
        FormatId::Docx,
        false,
        Vec::new(),
    )?;
    Ok((true, json!({})))
}

/// R7 sandbox-gated template document creation.
fn exec_new_from_template(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let limits = *session.resource_limits();
    let (tpl_pkg, src_path, is_global, warnings) = if let Some(raw_path) = opt_str(map, "path")? {
        let path = resolve_read_str(session, raw_path)?;
        let bytes = read_bounded_file(&path, limits.max_package_bytes)?;
        let sandboxed = session.import_via_sandbox_or_custom(
            &FormatId::Dotx,
            &bytes,
            &ImportOptions {
                limits,
                source_path: Some(path.clone()),
                template_open_mode: TemplateOpenMode::EditTemplate,
                ..ImportOptions::default()
            },
            &rocx_sandbox::SandboxPolicy::standard(),
        )?;
        let outcome = sandboxed.import;
        (outcome.package, Some(path), false, outcome.warnings)
    } else {
        let cfg = templates_config_from_map(session, map)?;
        let lang_tag = opt_str(map, "lang")?.unwrap_or("en-US");
        if let Some(dir) = &cfg.templates_dir {
            let candidate = dir.join(&cfg.normal_template_filename);
            if std::fs::symlink_metadata(&candidate).is_ok() {
                let _ = session.sandbox().resolve_read_path(&candidate)?;
            }
        }
        let (pkg, warns) = load_or_default_normal_template_for_lang(&cfg, lang_tag, &limits)
            .map_err(|e| CommandError::Io(IoError::Store(e)))?;
        (pkg, None, true, warns)
    };
    let doc_pkg = new_document_from_template(&tpl_pkg, src_path.as_deref(), is_global)
        .map_err(|e| CommandError::Io(IoError::Store(e)))?;
    session.replace_loaded_document(doc_pkg, None, None, FormatId::Docx, false, warnings)?;
    Ok((true, json!({})))
}

fn parse_template_open_mode(
    map: &serde_json::Map<String, Value>,
) -> Result<TemplateOpenMode, CommandError> {
    match opt_str(map, "templateMode")? {
        None | Some("editTemplate") => Ok(TemplateOpenMode::EditTemplate),
        Some("newDocument") => Ok(TemplateOpenMode::OpenAsNewDocument),
        Some(other) => Err(CommandError::BadRequest(format!(
            "unsupported templateMode `{other}`"
        ))),
    }
}

fn parse_sandbox_policy(
    map: &serde_json::Map<String, Value>,
) -> Result<rocx_sandbox::SandboxPolicy, CommandError> {
    let tier = match opt_str(map, "sandboxTier")? {
        None | Some("standard") => rocx_sandbox::RetryTier::Standard,
        Some("elevated") => rocx_sandbox::RetryTier::Elevated,
        Some(other) => {
            return Err(CommandError::BadRequest(format!(
                "unsupported sandboxTier `{other}`"
            )));
        }
    };
    let skip_embedded_media = opt_bool(map, "skipEmbeddedMedia")?.unwrap_or(false);
    Ok(rocx_sandbox::SandboxPolicy::for_tier(tier).with_skip_embedded_media(skip_embedded_media))
}

/// R7 sandbox-gated document open.
fn exec_open(session: &mut EditorSession, params: &Value) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw_path = req_str(map, "path")?;
    let path = resolve_read_str(session, raw_path)?;
    let open_as_copy = opt_bool(map, "openAsCopy")?.unwrap_or(false);
    let template_open_mode = parse_template_open_mode(map)?;
    let policy = parse_sandbox_policy(map)?;
    let mut limits = *session.resource_limits();
    if policy.tier == rocx_sandbox::RetryTier::Elevated {
        limits.max_xml_nodes = limits
            .max_xml_nodes
            .max(rocx_contracts::ResourceLimits::ELEVATED.max_xml_nodes);
    }
    let bytes = read_bounded_file(&path, limits.max_package_bytes)?;

    let registry = session.format_registry_arc();
    let ext = path.extension().and_then(|s| s.to_str());
    let fmt = match opt_str(map, "format")? {
        Some(raw_fmt) => parse_import_format(raw_fmt)?,
        None => registry.detect_format(&bytes, ext, None).ok_or_else(|| {
            CommandError::BadRequest(format!(
                "unable to recognize document format for `{}`",
                path.display()
            ))
        })?,
    };

    let sandboxed = session.import_via_sandbox_or_custom(
        &fmt,
        &bytes,
        &ImportOptions {
            limits,
            source_path: Some(path.clone()),
            template_open_mode,
            ..ImportOptions::default()
        },
        &policy,
    )?;
    let predecoded = std::sync::Arc::clone(&sandboxed.predecoded_media);
    let preprobed = std::sync::Arc::clone(&sandboxed.preprobed_media);
    let embedded_fonts = sandboxed.validated_embedded_fonts;
    let mut outcome = sandboxed.import;

    let cfg = templates_config_from_map(session, map)?;
    let tpl_update =
        apply_attached_template_opt(&mut outcome.package, cfg.templates_dir.as_deref(), &limits)?;
    let (tpl_json, tpl_warnings) = serialize_template_outcome(&tpl_update);
    outcome.warnings.extend(tpl_warnings);

    let converted_dotx_to_doc = matches!(fmt, FormatId::Dotx | FormatId::Dotm)
        && outcome.package.package_kind() == PackageKind::Document;
    let opened_format = if converted_dotx_to_doc {
        FormatId::Docx
    } else {
        fmt
    };
    let lossy = !crate::session::is_native_editable_format(&opened_format)
        || (outcome.lossy_source
            && matches!(
                opened_format,
                FormatId::Docx | FormatId::Dotx | FormatId::Docm | FormatId::Dotm
            ));
    let source_path = (!lossy && !converted_dotx_to_doc && !open_as_copy).then(|| path.clone());
    let display_name = (!converted_dotx_to_doc && !open_as_copy)
        .then(|| {
            path.file_name()
                .and_then(|s| s.to_str())
                .map(ToOwned::to_owned)
        })
        .flatten();

    let has_bound_source = source_path.is_some();
    let saved_fmt = opened_format.clone();
    session.replace_loaded_document(
        outcome.package,
        source_path,
        display_name,
        opened_format,
        lossy,
        outcome.warnings,
    )?;
    if !matches!(saved_fmt, FormatId::Custom(_)) {
        session.install_sandboxed_media_and_fonts(predecoded, preprobed, &embedded_fonts);
    }
    if has_bound_source {
        session.set_original_source_bytes(bytes, saved_fmt);
    }

    Ok((true, json!({ "templateUpdate": tpl_json })))
}

/// R7 sandbox-gated direct save to the bound `.docx`/`.dotx`/`.md`/`.odt` source.
fn exec_save(session: &mut EditorSession, params: &Value) -> Result<(bool, Value), CommandError> {
    let _ = obj_or_empty(params)?;
    if session.requires_save_as() {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "Lossy or unsaved document cannot overwrite source; use Save As (.docx) instead"
                .to_owned(),
        )));
    }
    let raw_source = session.lifecycle().source_path.clone().ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "Document has no bound path; use Save As (.docx) instead".to_owned(),
        ))
    })?;
    let fmt = session.lifecycle().opened_format.clone();
    if !crate::session::is_native_editable_format(&fmt) {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            "Source format is read-only; use Save As (.docx) instead".to_owned(),
        )));
    }
    let out = session.save_to_path_with_format_detailed(&raw_source, fmt, false)?;
    Ok((
        true,
        json!({
            "path": out.path.to_string_lossy(),
            "strippedCategories": out.stripped_categories,
            "syncedFromMarkdown": out.synced_from_markdown,
            "syncedFromOdt": out.synced_from_odt,
        }),
    ))
}

/// R7 sandbox-gated Save As binding to `.docx` / `.dotx` / `.md` / `.odt` / `.fodt` / `.hwpx`.
fn exec_save_as(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw_path = req_str(map, "path")?;
    let early_path = resolve_write_str(session, raw_path)?;
    let fmt = match opt_str(map, "format")? {
        Some("dotx") => FormatId::Dotx,
        Some("docm") => FormatId::Docm,
        Some("dotm") => FormatId::Dotm,
        Some("md" | "markdown") => FormatId::Markdown,
        Some("odt") => FormatId::Odt,
        Some("fodt") => FormatId::Fodt,
        Some("hwpx") => FormatId::Hwpx,
        Some("docx") => FormatId::Docx,
        None => match early_path
            .extension()
            .and_then(|s| s.to_str())
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("dotx") => FormatId::Dotx,
            Some("docm") => FormatId::Docm,
            Some("dotm") => FormatId::Dotm,
            Some("md" | "markdown") => FormatId::Markdown,
            Some("odt") => FormatId::Odt,
            Some("fodt") => FormatId::Fodt,
            Some("hwpx") => FormatId::Hwpx,
            _ => FormatId::Docx,
        },
        Some(other) => {
            return Err(CommandError::BadRequest(format!(
                "file.saveAs supports only `docx`, `dotx`, `docm`, `dotm`, `markdown`, `odt`, `fodt`, or `hwpx`, got `{other}`; use `file.export` for other formats"
            )));
        }
    };
    let raw_target = Path::new(raw_path.trim());
    let out = session.save_to_path_with_format_detailed(raw_target, fmt, true)?;
    Ok((
        true,
        json!({
            "path": out.path.to_string_lossy(),
            "strippedCategories": out.stripped_categories,
            "syncedFromMarkdown": out.synced_from_markdown,
            "syncedFromOdt": out.synced_from_odt,
        }),
    ))
}

/// R7 sandbox-gated non-destructive export (`.md`, `.odt`, `.pdf`, `.docx`, `.dotx`, `.rtf`, `.txt`, `.html`, `.epub`).
fn exec_export(session: &mut EditorSession, params: &Value) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw_path = req_str(map, "path")?;
    let early_path = resolve_write_str(session, raw_path)?;
    let fmt = match opt_str(map, "format")? {
        Some(raw) => parse_export_format(raw)?,
        None => infer_export_format(&early_path)?,
    };
    let raw_target = Path::new(raw_path.trim());
    let (written_path, byte_len, page_count, diagnostics) =
        session.export_to_path_with_format_diagnostics(raw_target, fmt)?;
    let mut payload = json!({
        "path": written_path.to_string_lossy(),
        "bytes": byte_len,
        "pageCount": page_count,
    });
    if !diagnostics.is_empty()
        && let Ok(diag_val) = serde_json::to_value(&diagnostics)
        && let Some(obj) = payload.as_object_mut()
    {
        obj.insert("diagnostics".to_owned(), diag_val);
    }
    Ok((true, payload))
}

fn exec_inspect_export_loss(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["format"])?;
    let raw_fmt = req_str(map, "format")?;
    let fmt = parse_export_format(raw_fmt)?;
    let report = session.inspect_export_loss(&fmt);
    Ok((
        false,
        json!({
            "format": report.format.as_str(),
            "hasLoss": report.has_loss(),
            "categories": report.categories,
            "i18nKeys": report.i18n_keys,
        }),
    ))
}

fn serialize_printer_info(info: &PrinterCapabilityInfo) -> Value {
    let trays: Vec<Value> = info
        .trays
        .iter()
        .map(|tray| {
            json!({
                "id": tray.id,
                "displayName": tray.display_name,
            })
        })
        .collect();
    json!({
        "name": info.name,
        "isDefault": info.is_default,
        "supportsDuplex": info.supports_duplex,
        "supportsColor": info.supports_color,
        "trays": trays,
    })
}

const PRINTER_CACHE_TTL: Duration = Duration::from_secs(5);
static PRINTER_DISCOVERY_CACHE: Mutex<Option<(Instant, Vec<PrinterCapabilityInfo>)>> =
    Mutex::new(None);

fn cached_or_discover_printers(force_refresh: bool) -> Vec<PrinterCapabilityInfo> {
    if !force_refresh
        && let Ok(guard) = PRINTER_DISCOVERY_CACHE.lock()
        && let Some((captured_at, cached)) = guard.as_ref()
        && captured_at.elapsed() < PRINTER_CACHE_TTL
    {
        return cached.clone();
    }
    let discovered = OsPrinterDiscovery.discover_printers();
    if let Ok(mut guard) = PRINTER_DISCOVERY_CACHE.lock() {
        *guard = Some((Instant::now(), discovered.clone()));
    }
    discovered
}

fn exec_print_list_printers(
    _session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["refresh"])?;
    let refresh = opt_bool(map, "refresh")?.unwrap_or(false);
    let discovered = cached_or_discover_printers(refresh);
    let printers: Vec<Value> = discovered.iter().map(serialize_printer_info).collect();
    Ok((false, json!({ "printers": printers })))
}

fn exec_print_plan_job(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "printerName",
            "tray",
            "duplex",
            "colorMode",
            "commentsMode",
            "rangeSpec",
            "parity",
            "copies",
            "collate",
            "imposition",
        ],
    )?;
    let (config, parity_label, imp_label) = parse_print_pipeline_config(map)?;
    let total_pages = session.ensure_print_layout_arc()?.total_pages();
    let planned_pages = build_print_plan(&config.job, total_pages)
        .map_err(|err| CommandError::BadRequest(err.to_string()))?;
    let sheet_count = compute_print_sheet_count(planned_pages.len(), config.imposition)?;

    Ok((
        false,
        json!({
            "valid": true,
            "totalDocumentPages": total_pages,
            "plannedPages": planned_pages,
            "plannedPageCount": planned_pages.len(),
            "sheetCount": sheet_count,
            "printerName": config.printer_name,
            "tray": config.tray,
            "duplex": config.duplex.as_id_str(),
            "colorMode": config.color_mode.as_id_str(),
            "commentsMode": config.comments_mode.as_id_str(),
            "rangeSpec": config.job.range_spec,
            "parity": parity_label,
            "copies": config.job.copies,
            "collate": config.job.collate,
            "imposition": imp_label,
        }),
    ))
}

fn parse_print_pipeline_config(
    map: &serde_json::Map<String, Value>,
) -> Result<(PrintPipelineConfig, &'static str, &'static str), CommandError> {
    let printer_name = match opt_str(map, "printerName")? {
        Some(raw) => Some(
            validate_printer_identifier(raw, "printerName")
                .map_err(|err| CommandError::BadRequest(err.to_string()))?,
        ),
        None => None,
    };
    let tray = match opt_str(map, "tray")? {
        Some(raw) => Some(
            validate_printer_identifier(raw, "tray")
                .map_err(|err| CommandError::BadRequest(err.to_string()))?,
        ),
        None => None,
    };
    let duplex = match opt_str(map, "duplex")? {
        Some(raw) => DuplexMode::from_id_str(raw)
            .ok_or_else(|| CommandError::BadRequest(format!("unsupported duplex mode `{raw}`")))?,
        None => DuplexMode::Simplex,
    };
    let color_mode = match opt_str(map, "colorMode")? {
        Some(raw) => PrintColorMode::from_id_str(raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unsupported print color mode `{raw}`"))
        })?,
        None => PrintColorMode::Color,
    };
    let comments_mode = match opt_str(map, "commentsMode")? {
        Some(raw) => PrintCommentsMode::from_id_str(raw).ok_or_else(|| {
            CommandError::BadRequest(format!("unsupported print comments mode `{raw}`"))
        })?,
        None => PrintCommentsMode::None,
    };
    let (parity, parity_label) = match opt_str(map, "parity")? {
        Some(raw) => parse_print_parity(raw)?,
        None => (PrintParity::All, "all"),
    };
    let (imposition, imp_label) = parse_print_imposition(map.get("imposition"))?;
    let config = PrintPipelineConfig {
        job: PrintJobConfig {
            range_spec: opt_str(map, "rangeSpec")?.map(str::to_owned),
            parity,
            copies: opt_u32(map, "copies")?.unwrap_or(1),
            collate: opt_bool(map, "collate")?.unwrap_or(true),
        },
        imposition,
        sheet_size: None,
        printer_name,
        tray,
        duplex,
        color_mode,
        comments_mode,
    };
    Ok((config, parity_label, imp_label))
}

fn parse_print_parity(raw: &str) -> Result<(PrintParity, &'static str), CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "all" => Ok((PrintParity::All, "all")),
        "odd" | "oddonly" | "odd_only" | "odd-only" => Ok((PrintParity::OddOnly, "oddOnly")),
        "even" | "evenonly" | "even_only" | "even-only" => Ok((PrintParity::EvenOnly, "evenOnly")),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported print parity `{raw}`"
        ))),
    }
}

fn parse_print_imposition(
    raw: Option<&Value>,
) -> Result<(ImpositionMode, &'static str), CommandError> {
    match raw {
        None | Some(Value::Null) => Ok((ImpositionMode::Single, "single")),
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "single" => Ok((ImpositionMode::Single, "single")),
            "2up" | "twoup" | "nup2" => Ok((
                ImpositionMode::NUp {
                    pages_per_sheet: NUpCount::Two,
                    order: NUpOrder::default(),
                    draw_borders: false,
                },
                "nUp",
            )),
            "4up" | "fourup" | "nup4" => Ok((
                ImpositionMode::NUp {
                    pages_per_sheet: NUpCount::Four,
                    order: NUpOrder::default(),
                    draw_borders: false,
                },
                "nUp",
            )),
            "6up" | "sixup" | "nup6" => Ok((
                ImpositionMode::NUp {
                    pages_per_sheet: NUpCount::Six,
                    order: NUpOrder::default(),
                    draw_borders: false,
                },
                "nUp",
            )),
            "9up" | "nineup" | "nup9" => Ok((
                ImpositionMode::NUp {
                    pages_per_sheet: NUpCount::Nine,
                    order: NUpOrder::default(),
                    draw_borders: false,
                },
                "nUp",
            )),
            "16up" | "sixteenup" | "nup16" => Ok((
                ImpositionMode::NUp {
                    pages_per_sheet: NUpCount::Sixteen,
                    order: NUpOrder::default(),
                    draw_borders: false,
                },
                "nUp",
            )),
            "booklet" => Ok((
                ImpositionMode::Booklet {
                    binding: BookletBinding::Left,
                    draw_fold_marks: true,
                },
                "booklet",
            )),
            _ => Err(CommandError::BadRequest(format!(
                "unsupported print imposition `{s}`"
            ))),
        },
        Some(Value::Object(obj)) => parse_print_imposition_object(obj),
        Some(_) => Err(CommandError::BadRequest(
            "`imposition` must be a string, object, or null".to_owned(),
        )),
    }
}

fn parse_print_imposition_object(
    obj: &serde_json::Map<String, Value>,
) -> Result<(ImpositionMode, &'static str), CommandError> {
    let mode = opt_str(obj, "mode")?
        .or(opt_str(obj, "kind")?)
        .unwrap_or("single");
    match mode.trim().to_ascii_lowercase().as_str() {
        "single" => {
            reject_unknown_keys(obj, &["mode", "kind"])?;
            Ok((ImpositionMode::Single, "single"))
        }
        "nup" => {
            reject_unknown_keys(
                obj,
                &["mode", "kind", "pagesPerSheet", "order", "drawBorders"],
            )?;
            let count = parse_nup_count(opt_u32(obj, "pagesPerSheet")?.unwrap_or(2))?;
            let order = match opt_str(obj, "order")? {
                Some(raw) => parse_nup_order(raw)?,
                None => NUpOrder::default(),
            };
            let draw_borders = opt_bool(obj, "drawBorders")?.unwrap_or(false);
            Ok((
                ImpositionMode::NUp {
                    pages_per_sheet: count,
                    order,
                    draw_borders,
                },
                "nUp",
            ))
        }
        "booklet" => {
            reject_unknown_keys(obj, &["mode", "kind", "binding", "drawFoldMarks"])?;
            let binding = match opt_str(obj, "binding")? {
                Some(raw) => parse_booklet_binding(raw)?,
                None => BookletBinding::default(),
            };
            let draw_fold_marks = opt_bool(obj, "drawFoldMarks")?.unwrap_or(true);
            Ok((
                ImpositionMode::Booklet {
                    binding,
                    draw_fold_marks,
                },
                "booklet",
            ))
        }
        _ => Err(CommandError::BadRequest(format!(
            "unsupported print imposition `{mode}`"
        ))),
    }
}

fn parse_nup_count(count: u32) -> Result<NUpCount, CommandError> {
    match count {
        2 => Ok(NUpCount::Two),
        4 => Ok(NUpCount::Four),
        6 => Ok(NUpCount::Six),
        9 => Ok(NUpCount::Nine),
        16 => Ok(NUpCount::Sixteen),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported N-up pagesPerSheet `{count}`"
        ))),
    }
}

fn parse_nup_order(raw: &str) -> Result<NUpOrder, CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "lefttorighttoptobottom" | "ltr_ttb" => Ok(NUpOrder::LeftToRightTopToBottom),
        "toptobottomlefttoright" | "ttb_ltr" => Ok(NUpOrder::TopToBottomLeftToRight),
        "righttolefttoptobottom" | "rtl_ttb" => Ok(NUpOrder::RightToLeftTopToBottom),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported N-up order `{raw}`"
        ))),
    }
}

fn parse_booklet_binding(raw: &str) -> Result<BookletBinding, CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "left" => Ok(BookletBinding::Left),
        "right" => Ok(BookletBinding::Right),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported booklet binding `{raw}`"
        ))),
    }
}

fn compute_print_sheet_count(
    planned_pages: usize,
    imposition: ImpositionMode,
) -> Result<usize, CommandError> {
    match imposition {
        ImpositionMode::Single => Ok(planned_pages),
        ImpositionMode::NUp {
            pages_per_sheet, ..
        } => Ok(planned_pages.div_ceil(pages_per_sheet.pages_per_sheet())),
        ImpositionMode::Booklet { binding, .. } => booklet_sheet_pairs(planned_pages, binding)
            .map(|pairs| pairs.len())
            .map_err(|err| CommandError::BadRequest(err.to_string())),
    }
}

fn exec_set_locale(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw = req_str(map, "locale")?;
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 32 || !is_xml_safe(trimmed) {
        return Err(CommandError::BadRequest("invalid locale tag".to_owned()));
    }
    let locale = Locale::from_bcp47(trimmed);
    let prev = session.locale();
    session.set_locale(locale);
    Ok((prev != locale, json!({ "locale": trimmed })))
}

/// R7 sandbox-gated helper enforcing Call 2 `<w:attachedTemplate>` trust classification.
fn exec_update_attached_template(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let confirm = opt_bool(map, "confirm")?.unwrap_or(false);
    let cfg = templates_config_from_map(session, map)?;
    let trusted_dir = cfg.templates_dir.as_deref();

    let Some(status) = inspect_attached_template_opt(session.package(), trusted_dir) else {
        return Ok((false, json!({ "status": "none" })));
    };
    let tpl_path =
        resolve_trusted_attached_template_path(session.sandbox(), &status, trusted_dir, confirm)?;
    let limits = *session.resource_limits();
    let bytes = read_bounded_file(&tpl_path, limits.max_package_bytes)?;
    let sandboxed = session.import_via_sandbox_or_custom(
        &FormatId::Dotx,
        &bytes,
        &ImportOptions {
            limits,
            source_path: Some(tpl_path.clone()),
            template_open_mode: TemplateOpenMode::EditTemplate,
            ..ImportOptions::default()
        },
        &rocx_sandbox::SandboxPolicy::standard(),
    )?;
    let outcome = sandboxed.import;
    session.apply_style_op(
        StyleOp::ImportStylesFromTemplate {
            source: outcome.package,
            style_ids: None,
            include_doc_defaults: true,
            overwrite_existing: true,
        },
        TransactionOptions::interactive(),
    )?;
    Ok((
        true,
        json!({
            "status": "updated",
            "target": status.raw_target,
            "localPath": tpl_path.to_string_lossy()
        }),
    ))
}

fn resolve_trusted_attached_template_path(
    sandbox: &PathSandbox,
    status: &rocx_store::AttachedTemplateStatus,
    trusted_dir: Option<&Path>,
    confirm: bool,
) -> Result<PathBuf, CommandError> {
    match status.policy {
        TemplateTargetPolicy::BlockUnc
        | TemplateTargetPolicy::BlockRemote
        | TemplateTargetPolicy::Invalid => Err(CommandError::Rejected(
            StoreRejection::InvalidOperation(format!(
                "blocked untrusted attached template `{}`",
                status.raw_target
            )),
        )),
        TemplateTargetPolicy::PromptUserLocal if !confirm => Err(CommandError::Rejected(
            StoreRejection::InvalidOperation(format!(
                "attached template `{}` outside trusted directory requires explicit confirmation",
                status.raw_target
            )),
        )),
        TemplateTargetPolicy::AllowAutoUpdate => {
            let candidate = status.local_path.as_deref().ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                    "attached template `{}` could not resolve to a local path",
                    status.raw_target
                )))
            })?;
            let resolved = sandbox.resolve_read_path(candidate)?;
            ensure_canonical_dotx_in_trusted_dir(trusted_dir, &resolved)
        }
        TemplateTargetPolicy::PromptUserLocal => {
            let candidate = status.local_path.as_deref().ok_or_else(|| {
                CommandError::Rejected(StoreRejection::InvalidOperation(format!(
                    "attached template `{}` could not resolve to a local path",
                    status.raw_target
                )))
            })?;
            sandbox.resolve_read_path(candidate)
        }
    }
}

fn ensure_canonical_dotx_in_trusted_dir(
    trusted_dir: Option<&Path>,
    candidate: &Path,
) -> Result<PathBuf, CommandError> {
    let trusted_dir = trusted_dir.ok_or_else(|| {
        CommandError::Rejected(StoreRejection::InvalidOperation(
            "trusted templates directory is not configured for auto-update".to_owned(),
        ))
    })?;
    if !candidate
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dotx"))
    {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            format!(
                "auto-update attached template `{}` must use .dotx extension",
                candidate.display()
            ),
        )));
    }
    let canon_dir = std::fs::canonicalize(trusted_dir).map_err(|_| {
        CommandError::Rejected(StoreRejection::InvalidOperation(format!(
            "trusted templates directory `{}` could not be canonicalized",
            trusted_dir.display()
        )))
    })?;
    let canon_target = std::fs::canonicalize(candidate).map_err(|_| {
        CommandError::Rejected(StoreRejection::InvalidOperation(format!(
            "attached template `{}` escapes trusted templates directory or does not exist",
            candidate.display()
        )))
    })?;
    if !canon_target.starts_with(&canon_dir) || canon_target == canon_dir {
        return Err(CommandError::Rejected(StoreRejection::InvalidOperation(
            format!(
                "attached template `{}` escapes trusted templates directory",
                candidate.display()
            ),
        )));
    }
    Ok(canon_target)
}

fn apply_attached_template_opt(
    package: &mut OoxmlPackage,
    trusted_dir: Option<&Path>,
    limits: &rocx_contracts::ResourceLimits,
) -> Result<TemplateUpdateOutcome, CommandError> {
    // An empty non-absolute path never satisfies `AllowAutoUpdate` in
    // `classify_attached_template_target` and prevents any disk read when
    // `templatesDir` is omitted (`confirm = false`).
    let dir = trusted_dir.unwrap_or_else(|| Path::new(""));
    apply_attached_template_on_open(package, dir, limits, false)
        .map_err(|e| CommandError::Io(IoError::Store(e)))
}

fn inspect_attached_template_opt(
    package: &OoxmlPackage,
    trusted_dir: Option<&Path>,
) -> Option<rocx_store::AttachedTemplateStatus> {
    let dir = trusted_dir.unwrap_or_else(|| Path::new(""));
    inspect_attached_template(package, dir)
}

fn exec_view_chrome_mode(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let mode = match req_str(map, "mode")? {
        "modern" | "modernRibbon" | "ribbon" => ChromeMode::ModernRibbon,
        "classic" | "classicMenus" | "menus" => ChromeMode::ClassicMenus,
        other => {
            return Err(CommandError::BadRequest(format!(
                "unsupported chrome mode `{other}`"
            )));
        }
    };
    let prev = session.chrome_mode();
    session.set_chrome_mode(mode);
    Ok((prev != mode, json!({})))
}

fn exec_view_direction(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let next = match opt_str(map, "direction")? {
        None | Some("auto") => None,
        Some("ltr") | Some("Ltr") => Some(TextDirection::Ltr),
        Some("rtl") | Some("Rtl") => Some(TextDirection::Rtl),
        Some(other) => {
            return Err(CommandError::BadRequest(format!(
                "unsupported direction `{other}`"
            )));
        }
    };
    let prev = session.direction();
    session.set_direction_override(next);
    Ok((
        true,
        json!({ "previous": format!("{prev:?}"), "current": format!("{:?}", session.direction()) }),
    ))
}

fn exec_view_zoom_in(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let step = opt_f64(map, "step")?.unwrap_or(0.10);
    if !step.is_finite() || step <= 0.0 {
        return Err(CommandError::BadRequest(
            "zoom step must be positive".to_owned(),
        ));
    }
    let next = (session.zoom() + step).clamp(MIN_ZOOM, MAX_ZOOM);
    let changed = (next - session.zoom()).abs() > f64::EPSILON;
    session.set_zoom(next)?;
    Ok((changed, json!({ "zoom": next })))
}

fn exec_view_zoom_out(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let step = opt_f64(map, "step")?.unwrap_or(0.10);
    if !step.is_finite() || step <= 0.0 {
        return Err(CommandError::BadRequest(
            "zoom step must be positive".to_owned(),
        ));
    }
    let next = (session.zoom() - step).clamp(MIN_ZOOM, MAX_ZOOM);
    let changed = (next - session.zoom()).abs() > f64::EPSILON;
    session.set_zoom(next)?;
    Ok((changed, json!({ "zoom": next })))
}

fn exec_view_set_zoom(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let zoom = req_f64(map, "zoom")?;
    let prev = session.zoom();
    session.set_zoom(zoom)?;
    let actual = session.zoom();
    let changed = (actual - prev).abs() > f64::EPSILON;
    Ok((changed, json!({ "zoom": actual })))
}

const VIEWPORT_FIT_PADDING_PT: f64 = 32.0;
const MIN_OPTIMAL_CONTENT_WIDTH_PT: f64 = 72.0;

fn require_positive_viewport_dim(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<f64, CommandError> {
    let val = req_f64(map, key)?;
    if !val.is_finite() || val <= 0.0 {
        return Err(CommandError::BadRequest(format!(
            "{key} must be a finite positive number"
        )));
    }
    Ok(val)
}

fn active_page_metrics(session: &mut EditorSession) -> Result<(f64, f64, f64), CommandError> {
    let focus = session.selection().focus();
    let layout = session.ensure_layout()?;
    let page_idx = rocx_layout::caret_at(layout, &focus).map_or(0, |c| c.page_index);
    let page = layout
        .pages
        .get(page_idx)
        .or_else(|| layout.pages.first())
        .ok_or_else(|| CommandError::BadRequest("document has no laid-out pages".to_owned()))?;
    if !page.width_pt.is_finite()
        || page.width_pt <= 0.0
        || !page.height_pt.is_finite()
        || page.height_pt <= 0.0
    {
        return Err(CommandError::BadRequest(
            "active page has invalid dimensions".to_owned(),
        ));
    }
    let raw_content_w = page.content_rect.width();
    let content_w = if raw_content_w.is_finite() {
        raw_content_w.max(MIN_OPTIMAL_CONTENT_WIDTH_PT)
    } else {
        MIN_OPTIMAL_CONTENT_WIDTH_PT
    };
    Ok((page.width_pt, page.height_pt, content_w))
}

fn apply_computed_zoom(
    session: &mut EditorSession,
    raw_zoom: f64,
) -> Result<(bool, Value), CommandError> {
    if !raw_zoom.is_finite() {
        return Err(CommandError::BadRequest(
            "computed zoom must be finite".to_owned(),
        ));
    }
    let clamped = raw_zoom.clamp(MIN_ZOOM, MAX_ZOOM);
    let prev = session.zoom();
    session.set_zoom(clamped)?;
    let actual = session.zoom();
    let changed = (actual - prev).abs() > f64::EPSILON;
    Ok((changed, json!({ "zoom": actual })))
}

fn exec_view_zoom_fit_width(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let viewport_w = require_positive_viewport_dim(map, "viewportWidthPt")?;
    let (page_w, _, _) = active_page_metrics(session)?;
    apply_computed_zoom(session, viewport_w / (page_w + VIEWPORT_FIT_PADDING_PT))
}

fn exec_view_zoom_fit_page(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let viewport_w = require_positive_viewport_dim(map, "viewportWidthPt")?;
    let viewport_h = require_positive_viewport_dim(map, "viewportHeightPt")?;
    let (page_w, page_h, _) = active_page_metrics(session)?;
    let w_factor = viewport_w / (page_w + VIEWPORT_FIT_PADDING_PT);
    let h_factor = viewport_h / (page_h + VIEWPORT_FIT_PADDING_PT);
    apply_computed_zoom(session, w_factor.min(h_factor))
}

fn exec_view_zoom_optimal(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let viewport_w = require_positive_viewport_dim(map, "viewportWidthPt")?;
    let (_, _, content_w) = active_page_metrics(session)?;
    apply_computed_zoom(session, (viewport_w - VIEWPORT_FIT_PADDING_PT) / content_w)
}

fn can_hide_whitespace(session: &EditorSession) -> bool {
    session.view_mode() == DocumentViewMode::PrintLayout
        && session.page_spread_mode() == PageSpreadMode::SinglePage
}

fn can_toggle_hide_whitespace(session: &EditorSession) -> CanExecuteState {
    if can_hide_whitespace(session) {
        enabled_state(session.hide_whitespace())
    } else {
        localized_disabled(session, "disabledReason.hideWhitespacePrintSingleOnly")
    }
}

fn can_toggle_full_screen(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.full_screen())
}

fn can_toggle_split_view(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.split_view_mode() == SplitViewMode::TopBottom)
}

fn can_toggle_split_side_by_side(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.split_view_mode() == SplitViewMode::SideBySide)
}

fn can_view_print_preview(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.view_mode() == DocumentViewMode::PrintPreview)
}

fn can_toggle_dark_canvas(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.dark_canvas())
}

fn can_toggle_gridlines(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.show_gridlines())
}

fn can_toggle_snap_to_grid(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.snap_to_grid())
}

fn can_toggle_baseline_grid(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.show_baseline_grid())
}

fn can_toggle_boundaries(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.show_boundaries())
}

const fn view_mode_str(mode: DocumentViewMode) -> &'static str {
    match mode {
        DocumentViewMode::PrintLayout => "printLayout",
        DocumentViewMode::WebLayout => "webLayout",
        DocumentViewMode::Draft => "draft",
        DocumentViewMode::Outline => "outline",
        DocumentViewMode::ReadMode => "readMode",
        DocumentViewMode::PrintPreview => "printPreview",
    }
}

fn parse_view_mode(raw: &str) -> Result<DocumentViewMode, CommandError> {
    match raw {
        "printLayout" | "PrintLayout" | "print_layout" => Ok(DocumentViewMode::PrintLayout),
        "webLayout" | "WebLayout" | "web_layout" => Ok(DocumentViewMode::WebLayout),
        "draft" | "Draft" | "draftView" | "draft_view" => Ok(DocumentViewMode::Draft),
        "outline" | "Outline" | "outlineView" | "outline_view" => Ok(DocumentViewMode::Outline),
        "readMode" | "ReadMode" | "read_mode" => Ok(DocumentViewMode::ReadMode),
        "printPreview" | "PrintPreview" | "print_preview" => Ok(DocumentViewMode::PrintPreview),
        other => Err(CommandError::BadRequest(format!(
            "unsupported view mode `{other}`"
        ))),
    }
}

const fn page_spread_str(mode: PageSpreadMode) -> &'static str {
    match mode {
        PageSpreadMode::SinglePage => "singlePage",
        PageSpreadMode::MultiPage => "multiPage",
        PageSpreadMode::BookView => "bookView",
    }
}

fn parse_page_spread(raw: &str) -> Result<PageSpreadMode, CommandError> {
    match raw {
        "singlePage" | "SinglePage" | "single_page" | "single" => Ok(PageSpreadMode::SinglePage),
        "multiPage" | "MultiPage" | "multi_page" | "multi" => Ok(PageSpreadMode::MultiPage),
        "bookView" | "BookView" | "book_view" | "book" => Ok(PageSpreadMode::BookView),
        other => Err(CommandError::BadRequest(format!(
            "unsupported page spread mode `{other}`"
        ))),
    }
}

const fn print_preview_grid_str(grid: PrintPreviewGrid) -> &'static str {
    match grid {
        PrintPreviewGrid::Single => "single",
        PrintPreviewGrid::TwoUp => "twoUp",
        PrintPreviewGrid::FourUp => "fourUp",
        PrintPreviewGrid::SixUp => "sixUp",
        PrintPreviewGrid::BookSpread => "bookSpread",
    }
}

fn parse_print_preview_grid(raw: &str) -> Result<PrintPreviewGrid, CommandError> {
    match raw {
        "single" | "Single" | "1up" | "oneUp" => Ok(PrintPreviewGrid::Single),
        "twoUp" | "TwoUp" | "two_up" | "2up" => Ok(PrintPreviewGrid::TwoUp),
        "fourUp" | "FourUp" | "four_up" | "4up" => Ok(PrintPreviewGrid::FourUp),
        "sixUp" | "SixUp" | "six_up" | "6up" => Ok(PrintPreviewGrid::SixUp),
        "bookSpread" | "BookSpread" | "book_spread" | "book" => Ok(PrintPreviewGrid::BookSpread),
        other => Err(CommandError::BadRequest(format!(
            "unsupported print preview grid `{other}`"
        ))),
    }
}

fn exec_view_set_view_mode(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["mode"])?;
    let next = parse_view_mode(req_str(map, "mode")?)?;
    let prev = session.view_mode();
    session.set_view_mode(next);
    Ok((prev != next, json!({ "mode": view_mode_str(next) })))
}

fn parse_editor_mode(raw: &str) -> Result<EditorMode, CommandError> {
    EditorMode::parse_str(raw)
        .ok_or_else(|| CommandError::BadRequest(format!("unsupported editor mode `{raw}`")))
}

fn set_session_track_revisions(
    session: &mut EditorSession,
    enabled: bool,
) -> Result<(), CommandError> {
    let mark = Some(session.final_selection_mark());
    session.with_atomic_package_undo(StoryScope::Body, mark, |store| {
        TrackedAuthoringEngine::set_track_revisions(store, enabled)?;
        Ok(((), None))
    })
}

fn enter_reviewing_mode(
    session: &mut EditorSession,
    prot_edit: DocumentProtectionEdit,
    enforced: bool,
) -> Result<(), CommandError> {
    if enforced
        && matches!(
            prot_edit,
            DocumentProtectionEdit::ReadOnly
                | DocumentProtectionEdit::Comments
                | DocumentProtectionEdit::Forms
        )
    {
        return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
    }
    session.set_viewing_mode(false);
    if !session.is_tracked_authoring() {
        set_session_track_revisions(session, true)?;
    }
    if matches!(
        session.markup_mode(),
        MarkupViewMode::NoMarkup | MarkupViewMode::Original
    ) {
        session.set_markup_mode(MarkupViewMode::SimpleMarkup);
    }
    if session.view_mode() == DocumentViewMode::ReadMode {
        session.set_view_mode(DocumentViewMode::PrintLayout);
    }
    Ok(())
}

fn enter_editing_mode(
    session: &mut EditorSession,
    prot_edit: DocumentProtectionEdit,
    enforced: bool,
) -> Result<(), CommandError> {
    if enforced {
        match prot_edit {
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
            DocumentProtectionEdit::None => {}
        }
    }
    session.set_viewing_mode(false);
    if read_tracking_settings(session.package()).track_revisions {
        set_session_track_revisions(session, false)?;
    }
    if session.view_mode() == DocumentViewMode::ReadMode {
        session.set_view_mode(DocumentViewMode::PrintLayout);
    }
    Ok(())
}

fn exec_view_set_editor_mode(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["mode"])?;
    let target = parse_editor_mode(req_str(map, "mode")?)?;
    let prev = session.editor_mode();
    let prot = read_document_protection(session.package());

    match target {
        EditorMode::Viewing => session.set_viewing_mode(true),
        EditorMode::Reviewing => enter_reviewing_mode(session, prot.edit, prot.enforced)?,
        EditorMode::Editing => enter_editing_mode(session, prot.edit, prot.enforced)?,
    }

    let current = session.editor_mode();
    Ok((
        prev != current,
        json!({
            "mode": current.as_str(),
            "editorMode": current.as_str(),
            "trackRevisions": session.is_tracked_authoring(),
        }),
    ))
}

fn exec_view_set_page_spread(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["spread", "mode"])?;
    let raw = match (opt_str(map, "spread")?, opt_str(map, "mode")?) {
        (Some(s), None) | (None, Some(s)) => s,
        (Some(s), Some(m)) if s == m => s,
        (Some(_), Some(_)) => {
            return Err(CommandError::BadRequest(
                "conflicting `spread` and `mode` values".to_owned(),
            ));
        }
        (None, None) => {
            return Err(CommandError::BadRequest(
                "missing required string `spread`".to_owned(),
            ));
        }
    };
    let next = parse_page_spread(raw)?;
    let prev = session.page_spread_mode();
    session.set_page_spread_mode(next);
    Ok((prev != next, json!({ "spread": page_spread_str(next) })))
}

fn exec_view_toggle_hide_whitespace(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    if !can_hide_whitespace(session) {
        return Err(CommandError::BadRequest(localized_reason(
            session,
            "disabledReason.hideWhitespacePrintSingleOnly",
        )));
    }
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["hide", "value", "enabled"])?;
    let prev = session.hide_whitespace();
    let explicit = opt_bool(map, "hide")?
        .or(opt_bool(map, "value")?)
        .or(opt_bool(map, "enabled")?);
    let next = explicit.unwrap_or(!prev);
    session.set_hide_whitespace(next);
    Ok((prev != next, json!({ "hideWhitespace": next })))
}

fn exec_view_toggle_full_screen(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["fullScreen", "active", "value", "enabled"])?;
    let prev = session.full_screen();
    let explicit = opt_bool(map, "fullScreen")?
        .or(opt_bool(map, "active")?)
        .or(opt_bool(map, "value")?)
        .or(opt_bool(map, "enabled")?);
    let next = explicit.unwrap_or(!prev);
    session.set_full_screen(next);
    Ok((prev != next, json!({ "fullScreen": next })))
}

fn parse_split_toggle_param(params: &Value) -> Result<Option<bool>, CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["split", "active", "value", "enabled"])?;
    Ok(opt_bool(map, "split")?
        .or(opt_bool(map, "active")?)
        .or(opt_bool(map, "value")?)
        .or(opt_bool(map, "enabled")?))
}

fn exec_view_toggle_split_view(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let explicit = parse_split_toggle_param(params)?;
    let prev_mode = session.split_view_mode();
    let next_mode = match explicit {
        Some(true) => SplitViewMode::TopBottom,
        Some(false) => SplitViewMode::None,
        None => {
            if prev_mode == SplitViewMode::TopBottom {
                SplitViewMode::None
            } else {
                SplitViewMode::TopBottom
            }
        }
    };
    session.set_split_view_mode(next_mode);
    Ok((
        prev_mode != next_mode,
        json!({
            "splitView": session.split_view(),
            "splitMode": next_mode.as_str(),
            "ratio": session.split_view_ratio(),
        }),
    ))
}

fn exec_view_toggle_split_side_by_side(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let explicit = parse_split_toggle_param(params)?;
    let prev_mode = session.split_view_mode();
    let next_mode = match explicit {
        Some(true) => SplitViewMode::SideBySide,
        Some(false) => {
            if prev_mode == SplitViewMode::SideBySide {
                SplitViewMode::None
            } else {
                prev_mode
            }
        }
        None => {
            if prev_mode == SplitViewMode::SideBySide {
                SplitViewMode::None
            } else {
                SplitViewMode::SideBySide
            }
        }
    };
    session.set_split_view_mode(next_mode);
    Ok((
        prev_mode != next_mode,
        json!({
            "splitSideBySide": next_mode == SplitViewMode::SideBySide,
            "splitView": session.split_view(),
            "splitMode": next_mode.as_str(),
            "ratio": session.split_view_ratio(),
        }),
    ))
}

fn exec_view_set_split_ratio(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["ratio", "value"])?;
    let raw = match (opt_f64(map, "ratio")?, opt_f64(map, "value")?) {
        (Some(r), None) | (None, Some(r)) => r,
        (Some(r), Some(v)) if (r - v).abs() <= f64::EPSILON => r,
        (Some(_), Some(_)) => {
            return Err(CommandError::BadRequest(
                "conflicting `ratio` and `value` parameters".to_owned(),
            ));
        }
        (None, None) => {
            return Err(CommandError::BadRequest(
                "missing required number `ratio`".to_owned(),
            ));
        }
    };
    let prev = session.split_view_ratio();
    let clamped = session.set_split_view_ratio(raw)?;
    let changed = (clamped - prev).abs() > f64::EPSILON;
    Ok((changed, json!({ "ratio": clamped })))
}

fn exec_view_set_print_preview_grid(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["grid", "mode"])?;
    let raw = match (opt_str(map, "grid")?, opt_str(map, "mode")?) {
        (Some(g), None) | (None, Some(g)) => g,
        (Some(g), Some(m)) if g == m => g,
        (Some(_), Some(_)) => {
            return Err(CommandError::BadRequest(
                "conflicting `grid` and `mode` values".to_owned(),
            ));
        }
        (None, None) => {
            return Err(CommandError::BadRequest(
                "missing required string `grid`".to_owned(),
            ));
        }
    };
    let next = parse_print_preview_grid(raw)?;
    let prev = session.print_preview_grid();
    session.set_print_preview_grid(next);
    Ok((
        prev != next,
        json!({ "grid": print_preview_grid_str(next) }),
    ))
}

fn exec_view_print_preview(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[])?;
    let prev = session.view_mode();
    session.set_view_mode(DocumentViewMode::PrintPreview);
    Ok((
        prev != DocumentViewMode::PrintPreview,
        json!({ "mode": view_mode_str(DocumentViewMode::PrintPreview) }),
    ))
}

const fn ui_theme_str(pref: UiThemePreference) -> &'static str {
    match pref {
        UiThemePreference::System => "system",
        UiThemePreference::Light => "light",
        UiThemePreference::Dark => "dark",
        UiThemePreference::HighContrastDark => "highContrastDark",
    }
}

fn parse_ui_theme(raw: &str) -> Result<UiThemePreference, CommandError> {
    match raw {
        "system" | "System" => Ok(UiThemePreference::System),
        "light" | "Light" => Ok(UiThemePreference::Light),
        "dark" | "Dark" => Ok(UiThemePreference::Dark),
        "highContrastDark" | "HighContrastDark" | "high_contrast_dark" | "highContrast" => {
            Ok(UiThemePreference::HighContrastDark)
        }
        other => Err(CommandError::BadRequest(format!(
            "unsupported UI theme `{other}`"
        ))),
    }
}

fn exec_view_set_theme(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["theme", "preference", "mode"])?;
    let mut chosen: Option<UiThemePreference> = None;
    for key in ["theme", "preference", "mode"] {
        if let Some(raw) = opt_str(map, key)? {
            let parsed = parse_ui_theme(raw)?;
            if let Some(prev_choice) = chosen
                && prev_choice != parsed
            {
                return Err(CommandError::BadRequest(
                    "conflicting `theme`, `preference`, and `mode` values".to_owned(),
                ));
            }
            chosen = Some(parsed);
        }
    }
    let next = chosen
        .ok_or_else(|| CommandError::BadRequest("missing required string `theme`".to_owned()))?;
    let prev = session.ui_theme_preference();
    session.set_ui_theme_preference(next);
    Ok((prev != next, json!({ "theme": ui_theme_str(next) })))
}

fn exec_toggle_visual_aid(
    session: &mut EditorSession,
    params: &Value,
    primary_key: &str,
    out_key: &str,
    get: fn(&EditorSession) -> bool,
    set: fn(&mut EditorSession, bool),
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &[primary_key, "active", "value", "enabled"])?;
    let prev = get(session);
    let explicit = opt_bool(map, primary_key)?
        .or(opt_bool(map, "active")?)
        .or(opt_bool(map, "value")?)
        .or(opt_bool(map, "enabled")?);
    let next = explicit.unwrap_or(!prev);
    set(session, next);
    Ok((prev != next, json!({ out_key: next })))
}

fn exec_view_toggle_dark_canvas(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "darkCanvas",
        "darkCanvas",
        EditorSession::dark_canvas,
        EditorSession::set_dark_canvas,
    )
}

fn exec_view_toggle_gridlines(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "showGridlines",
        "showGridlines",
        EditorSession::show_gridlines,
        EditorSession::set_show_gridlines,
    )
}

fn exec_view_toggle_snap_to_grid(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "snapToGrid",
        "snapToGrid",
        EditorSession::snap_to_grid,
        EditorSession::set_snap_to_grid,
    )
}

fn exec_view_toggle_baseline_grid(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "showBaselineGrid",
        "showBaselineGrid",
        EditorSession::show_baseline_grid,
        EditorSession::set_show_baseline_grid,
    )
}

fn exec_view_toggle_boundaries(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "showBoundaries",
        "showBoundaries",
        EditorSession::show_boundaries,
        EditorSession::set_show_boundaries,
    )
}

fn parse_grid_pt_param(
    map: &serde_json::Map<String, Value>,
    key: &str,
) -> Result<Option<f32>, CommandError> {
    if !map.contains_key(key) {
        return Ok(None);
    }
    let raw = req_f64(map, key)?;
    let min = f64::from(GridConfig::MIN_SPACING_PT);
    let max = f64::from(GridConfig::MAX_SPACING_PT);
    if !raw.is_finite() || !(min..=max).contains(&raw) {
        return Err(CommandError::BadRequest(format!(
            "`{key}` ({raw}) must be finite in {min}..={max}"
        )));
    }
    #[allow(clippy::cast_possible_truncation)]
    Ok(Some(raw as f32))
}

fn exec_view_set_grid_config(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["gridSpacingPt", "baselineStepPt"])?;
    let next_grid = parse_grid_pt_param(map, "gridSpacingPt")?;
    let next_base = parse_grid_pt_param(map, "baselineStepPt")?;
    if next_grid.is_none() && next_base.is_none() {
        return Err(CommandError::BadRequest(
            "expected `gridSpacingPt` or `baselineStepPt`".to_owned(),
        ));
    }
    let prev = session.grid_config();
    let candidate = GridConfig {
        grid_spacing_pt: next_grid.unwrap_or(prev.grid_spacing_pt),
        baseline_step_pt: next_base.unwrap_or(prev.baseline_step_pt),
    };
    let updated = session.set_grid_config(candidate)?;
    Ok((
        prev != updated,
        json!({
            "gridSpacingPt": updated.grid_spacing_pt,
            "baselineStepPt": updated.baseline_step_pt,
        }),
    ))
}

fn can_toggle_style_spotlight(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.show_style_spotlight())
}

fn can_toggle_language_tags(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.show_language_tags())
}

fn can_toggle_ribbon_collapsed(session: &EditorSession) -> CanExecuteState {
    enabled_state(session.ribbon_collapsed())
}

fn can_set_properties(session: &EditorSession) -> CanExecuteState {
    let prot = read_document_protection(session.package());
    if prot.enforced
        && matches!(
            prot.edit,
            DocumentProtectionEdit::ReadOnly
                | DocumentProtectionEdit::Comments
                | DocumentProtectionEdit::Forms
        )
    {
        return localized_disabled(session, "disabledReason.viewing");
    }
    enabled_state(false)
}

fn exec_view_set_ui_scale(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["scale", "uiScale", "factor", "value"])?;
    let mut chosen: Option<f64> = None;
    for key in ["scale", "uiScale", "factor", "value"] {
        if let Some(raw) = opt_f64(map, key)? {
            if let Some(prev_val) = chosen
                && (prev_val - raw).abs() > f64::EPSILON
            {
                return Err(CommandError::BadRequest(
                    "conflicting `scale`, `uiScale`, `factor`, and `value` values".to_owned(),
                ));
            }
            chosen = Some(raw);
        }
    }
    let raw = chosen
        .ok_or_else(|| CommandError::BadRequest("missing required number `scale`".to_owned()))?;
    if !raw.is_finite() {
        return Err(CommandError::BadRequest(format!(
            "UI scale ({raw}) must be finite in {}..={}",
            UiScale::MIN,
            UiScale::MAX
        )));
    }
    #[allow(clippy::cast_possible_truncation)]
    let candidate =
        UiScale::new(raw as f32).map_err(|e| CommandError::BadRequest(e.to_string()))?;
    let prev = session.ui_scale();
    let updated = session.set_ui_scale(candidate)?;
    Ok((
        (prev.factor() - updated.factor()).abs() > f32::EPSILON,
        json!({ "scale": updated.factor(), "uiScale": updated.factor() }),
    ))
}

fn exec_view_toggle_style_spotlight(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "showStyleSpotlight",
        "showStyleSpotlight",
        EditorSession::show_style_spotlight,
        EditorSession::set_show_style_spotlight,
    )
}

fn exec_view_toggle_language_tags(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    exec_toggle_visual_aid(
        session,
        params,
        "showLanguageTags",
        "showLanguageTags",
        EditorSession::show_language_tags,
        EditorSession::set_show_language_tags,
    )
}

fn exec_view_toggle_ribbon_collapsed(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &["collapsed", "ribbonCollapsed", "active", "value", "enabled"],
    )?;
    let prev = session.ribbon_collapsed();
    let explicit = opt_bool(map, "collapsed")?
        .or(opt_bool(map, "ribbonCollapsed")?)
        .or(opt_bool(map, "active")?)
        .or(opt_bool(map, "value")?)
        .or(opt_bool(map, "enabled")?);
    let next = explicit.unwrap_or(!prev);
    session.set_ribbon_collapsed(next);
    Ok((
        prev != next,
        json!({ "ribbonCollapsed": next, "collapsed": next }),
    ))
}

pub(crate) fn core_properties_to_json(props: &DocumentCoreProperties) -> Value {
    json!({
        "title": props.title,
        "subject": props.subject,
        "creator": props.creator,
        "keywords": props.keywords,
        "description": props.description,
        "category": props.category,
        "lastModifiedBy": props.last_modified_by,
        "created": props.created,
        "modified": props.modified,
    })
}

fn merge_core_prop_field(
    patch: Option<Option<String>>,
    existing: Option<String>,
) -> Option<String> {
    match patch {
        None => existing,
        Some(None) => None,
        Some(Some(s)) if s.is_empty() => None,
        Some(Some(s)) => Some(s),
    }
}

fn resolve_creator_patch(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Option<String>>, CommandError> {
    let creator = parse_double_opt_str(map, "creator")?;
    let author = parse_double_opt_str(map, "author")?;
    match (creator, author) {
        (Some(c), Some(a)) if c != a => Err(CommandError::BadRequest(
            "conflicting `creator` and `author` values".to_owned(),
        )),
        (Some(c), _) => Ok(Some(c)),
        (None, Some(a)) => Ok(Some(a)),
        (None, None) => Ok(None),
    }
}

fn parse_first_page_number_patch(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Option<u32>>, CommandError> {
    let Some(raw) = map.get("firstPageNumber") else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(Some(None));
    }
    let Some(n) = raw.as_u64().and_then(|v| u32::try_from(v).ok()) else {
        return Err(CommandError::BadRequest(
            "`firstPageNumber` must be an integer 1..=10000 or null".to_owned(),
        ));
    };
    if !(1..=10_000).contains(&n) {
        return Err(CommandError::BadRequest(
            "`firstPageNumber` must be within 1..=10000".to_owned(),
        ));
    }
    Ok(Some(Some(n)))
}

fn parse_custom_properties_patch(
    map: &serde_json::Map<String, Value>,
) -> Result<Option<Vec<DocumentCustomProperty>>, CommandError> {
    let Some(raw) = map.get("custom") else {
        return Ok(None);
    };
    let parsed: Vec<DocumentCustomProperty> = serde_json::from_value(raw.clone())
        .map_err(|e| CommandError::BadRequest(format!("invalid `custom` properties array: {e}")))?;
    validate_custom_properties_list(&parsed)
        .map_err(|e| CommandError::BadRequest(e.to_string()))?;
    Ok(Some(parsed))
}

fn exec_doc_set_properties(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(
        map,
        &[
            "title",
            "subject",
            "creator",
            "author",
            "keywords",
            "description",
            "category",
            "lastModifiedBy",
            "created",
            "modified",
            "firstPageNumber",
            "custom",
        ],
    )?;
    if map.is_empty() {
        return Err(CommandError::BadRequest(
            "doc.setProperties requires at least one property field".to_owned(),
        ));
    }

    let first_page_patch = parse_first_page_number_patch(map)?;
    let custom_patch = parse_custom_properties_patch(map)?;

    let prev = read_core_properties(session.package());
    let creator_patch = resolve_creator_patch(map)?;
    let next = DocumentCoreProperties {
        title: merge_core_prop_field(parse_double_opt_str(map, "title")?, prev.title.clone()),
        subject: merge_core_prop_field(parse_double_opt_str(map, "subject")?, prev.subject.clone()),
        creator: merge_core_prop_field(creator_patch, prev.creator.clone()),
        keywords: merge_core_prop_field(
            parse_double_opt_str(map, "keywords")?,
            prev.keywords.clone(),
        ),
        description: merge_core_prop_field(
            parse_double_opt_str(map, "description")?,
            prev.description.clone(),
        ),
        category: merge_core_prop_field(
            parse_double_opt_str(map, "category")?,
            prev.category.clone(),
        ),
        last_modified_by: merge_core_prop_field(
            parse_double_opt_str(map, "lastModifiedBy")?,
            prev.last_modified_by.clone(),
        ),
        created: merge_core_prop_field(parse_double_opt_str(map, "created")?, prev.created.clone()),
        modified: merge_core_prop_field(
            parse_double_opt_str(map, "modified")?,
            prev.modified.clone(),
        ),
    };
    next.validate()
        .map_err(|e| CommandError::BadRequest(e.to_string()))?;

    let mut mutated = false;
    if next != prev {
        session.apply_lifecycle_op(
            &LifecycleOp::SetCoreProperties(next.clone()),
            TransactionOptions::interactive(),
        )?;
        mutated = true;
    }
    if let Some(next_custom) = custom_patch
        && next_custom != read_custom_properties(session.package())
    {
        session.apply_lifecycle_op(
            &LifecycleOp::SetCustomProperties(next_custom),
            TransactionOptions::interactive(),
        )?;
        mutated = true;
    }
    if let Some(start) = first_page_patch
        && start != read_first_section_page_number_start(session.package())
    {
        session.transact_story(
            StoryScope::Body,
            [TreeDocOp::SetSectionPageNumberStart { start }],
            TransactionOptions::interactive(),
        )?;
        mutated = true;
    }

    Ok((
        mutated,
        json!({
            "core": core_properties_to_json(&next),
            "custom": read_custom_properties(session.package()),
            "firstPageNumber": read_first_section_page_number_start(session.package()),
        }),
    ))
}

fn exec_doc_set_default_tab_stop(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    reject_unknown_keys(map, &["twips", "pt"])?;
    let twips_opt = map
        .get("twips")
        .map(|v| {
            v.as_i64()
                .and_then(|n| i32::try_from(n).ok())
                .ok_or_else(|| CommandError::BadRequest("`twips` must be an integer".to_owned()))
        })
        .transpose()?;
    let pt_opt = opt_f64(map, "pt")?;
    let twips = match (twips_opt, pt_opt) {
        (Some(t), None) => t,
        (None, Some(pt)) if pt.is_finite() && (0.05..=1584.0).contains(&pt) => {
            (pt * 20.0).round() as i32
        }
        (None, Some(_)) => {
            return Err(CommandError::BadRequest(
                "`pt` must be within 0.05..=1584.0".to_owned(),
            ));
        }
        _ => {
            return Err(CommandError::BadRequest(
                "doc.setDefaultTabStop requires either `twips` or `pt`".to_owned(),
            ));
        }
    };
    if !(1..=31_680).contains(&twips) {
        return Err(CommandError::BadRequest(
            "`twips` must be within 1..=31680".to_owned(),
        ));
    }
    session.apply_lifecycle_op(
        &LifecycleOp::SetDefaultTabStop { twips },
        TransactionOptions::interactive(),
    )?;
    Ok((true, json!({ "twips": twips })))
}

fn serialize_template_outcome(
    outcome: &TemplateUpdateOutcome,
) -> (Value, Vec<rocx_contracts::ImportWarning>) {
    match outcome {
        TemplateUpdateOutcome::NoAttachedTemplate => (json!({ "status": "none" }), Vec::new()),
        TemplateUpdateOutcome::UpdateDisabled => (json!({ "status": "disabled" }), Vec::new()),
        TemplateUpdateOutcome::RequiresUserConsent {
            raw_target,
            local_path,
        } => (
            json!({
                "status": "requiresConsent",
                "target": raw_target,
                "localPath": local_path.to_string_lossy()
            }),
            Vec::new(),
        ),
        TemplateUpdateOutcome::Blocked {
            raw_target,
            policy: _,
            reason,
        } => (
            json!({
                "status": "blocked",
                "target": raw_target,
                "reason": reason
            }),
            Vec::new(),
        ),
        TemplateUpdateOutcome::UpdatedFromTemplate {
            target,
            report: _,
            warnings,
        } => (
            json!({
                "status": "updated",
                "target": target.to_string_lossy()
            }),
            warnings.clone(),
        ),
    }
}

fn strip_verbatim_disk_prefix(path: PathBuf) -> PathBuf {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if let Some(Component::Prefix(prefix)) = path.components().next()
            && matches!(prefix.kind(), Prefix::VerbatimDisk(_))
            && let Some(s) = path.to_str()
            && s.len() < 248
            && let Some(rest) = s.strip_prefix(r"\\?\")
        {
            return PathBuf::from(rest);
        }
    }
    path
}

fn templates_config_from_map(
    session: &EditorSession,
    map: &serde_json::Map<String, Value>,
) -> Result<TemplatesConfig, CommandError> {
    let mut cfg = TemplatesConfig::default();
    if let Some(dir_str) = opt_str(map, "templatesDir")? {
        let canon_dir = resolve_read_dir_str(session, dir_str)?;
        cfg.templates_dir = Some(strip_verbatim_disk_prefix(canon_dir));
        return Ok(cfg);
    }
    if session.sandbox().is_confined() {
        cfg.templates_dir = cfg
            .templates_dir
            .take()
            .and_then(|dir| session.sandbox().resolve_read_dir(&dir).ok())
            .map(strip_verbatim_disk_prefix);
    }
    Ok(cfg)
}

pub(crate) fn write_document_bytes(
    sandbox: &PathSandbox,
    raw_path: &Path,
    bytes: &[u8],
) -> Result<PathBuf, CommandError> {
    write_atomic_bytes(sandbox, raw_path, bytes)
}

fn parse_import_format(raw: &str) -> Result<FormatId, CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "docx" => Ok(FormatId::Docx),
        "dotx" => Ok(FormatId::Dotx),
        "docm" => Ok(FormatId::Docm),
        "dotm" => Ok(FormatId::Dotm),
        "doc" => Ok(FormatId::Doc),
        "md" | "markdown" => Ok(FormatId::Markdown),
        "odt" => Ok(FormatId::Odt),
        "fodt" => Ok(FormatId::Fodt),
        "hwpx" => Ok(FormatId::Hwpx),
        "pdf" => Ok(FormatId::Pdf),
        "rtf" => Ok(FormatId::Rtf),
        "txt" | "plaintext" | "plain_text" | "plain-text" => Ok(FormatId::PlainText),
        "html" | "htm" => Ok(FormatId::Html),
        "epub" => Ok(FormatId::Epub),
        "wpd" | "wp" | "wp5" | "wp6" | "wordperfect" => Ok(FormatId::Wpd),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported open format `{raw}`"
        ))),
    }
}

fn parse_export_format(raw: &str) -> Result<FormatId, CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "md" | "markdown" => Ok(FormatId::Markdown),
        "odt" => Ok(FormatId::Odt),
        "fodt" => Ok(FormatId::Fodt),
        "hwpx" => Ok(FormatId::Hwpx),
        "pdf" => Ok(FormatId::Pdf),
        "docx" => Ok(FormatId::Docx),
        "dotx" => Ok(FormatId::Dotx),
        "docm" => Ok(FormatId::Docm),
        "dotm" => Ok(FormatId::Dotm),
        "rtf" => Ok(FormatId::Rtf),
        "txt" | "plaintext" | "plain_text" | "plain-text" => Ok(FormatId::PlainText),
        "html" | "htm" => Ok(FormatId::Html),
        "epub" => Ok(FormatId::Epub),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported export format `{raw}`"
        ))),
    }
}

fn infer_export_format(path: &Path) -> Result<FormatId, CommandError> {
    EditorSession::infer_format_from_path(path).ok_or_else(|| {
        CommandError::BadRequest(format!(
            "cannot infer export format from `{}`",
            path.display()
        ))
    })
}

#[cfg(test)]
mod tests;
