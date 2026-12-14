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
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_contracts::{
        CommandId, ControlErrorCode, DocumentViewMode, PageSpreadMode, PrintPreviewGrid,
        ResourceLimits,
    };
    use rocx_io::{FormatId, FormatRegistry, ImportOptions};
    use rocx_store::{
        OoxmlAttribute, OoxmlElement, OoxmlPackage, PrefixTag, StyleDefinition, StyleKind, StyleOp,
        TreePackageStore, WML_NS, XmlNamespace, add_relationship, default_templates_dir,
        embedded_default_normal_dotx, ensure_settings_part, get_style, upsert_settings_element,
    };
    use serde_json::{Map, json};

    use crate::commands::CommandRequest;
    use crate::error::CommandError;
    use crate::sandbox::PathSandbox;
    use crate::session::{EditorSession, SessionConfig};

    use super::{strip_verbatim_disk_prefix, templates_config_from_map, write_document_bytes};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_io_ops_{prefix}_{}_{}",
                std::process::id(),
                seq
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(windows)]
    fn create_dir_link(target_dir: &Path, link_dir: &Path) {
        let output = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link_dir.to_string_lossy(),
                &target_dir.to_string_lossy(),
            ])
            .output()
            .expect("invoke mklink /J");
        assert!(
            output.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[cfg(unix)]
    fn create_dir_link(target_dir: &Path, link_dir: &Path) {
        std::os::unix::fs::symlink(target_dir, link_dir).expect("create symlink");
    }

    fn attach_external_template(pkg: &mut OoxmlPackage, target: &str) {
        let mut alloc = rocx_store::NodeIdAllocator::new();
        let settings_id = ensure_settings_part(pkg).unwrap();
        let rel_id = add_relationship(
            pkg,
            Some(&settings_id),
            rocx_store::REL_TYPE_ATTACHED_TEMPLATE,
            target,
            rocx_store::TargetMode::External,
        )
        .unwrap();
        let att_elem = OoxmlElement {
            id: alloc.alloc(),
            kind: rocx_store::NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: std::sync::Arc::from("attachedTemplate"),
            meta: None,
            attributes: Box::new([OoxmlAttribute::new(
                XmlNamespace::Rels,
                "id",
                Some(std::sync::Arc::from("r")),
                rel_id,
            )]),
            children: Box::new([]),
        };
        let upd_elem = OoxmlElement {
            id: alloc.alloc(),
            kind: rocx_store::NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: std::sync::Arc::from("updateStylesOnOpen"),
            meta: None,
            attributes: Box::new([]),
            children: Box::new([]),
        };
        upsert_settings_element(pkg, "attachedTemplate", Some(att_elem)).unwrap();
        upsert_settings_element(pkg, "updateStylesOnOpen", Some(upd_elem)).unwrap();
    }

    fn write_styled_dotx(path: &Path, style_id: &str) -> Vec<u8> {
        let mut tpl = TreePackageStore::new(embedded_default_normal_dotx());
        let mut style = StyleDefinition::new(StyleKind::Paragraph, style_id, style_id);
        style.based_on = Some("Normal".to_owned());
        tpl.apply_style_op(StyleOp::CreateStyle(style)).unwrap();
        let bytes = tpl.package().to_bytes().unwrap();
        std::fs::write(path, &bytes).unwrap();
        bytes
    }

    #[test]
    fn confined_templates_omit_default_dir_and_prevent_escape_and_oracle() {
        let root = TempDirGuard::new("tpl_sandbox");
        let read_dir = root.path().join("read");
        let templates_dir = read_dir.join("Templates");
        let outside_dir = root.path().join("outside");
        std::fs::create_dir_all(&templates_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let trusted_tpl = templates_dir.join("Trusted.dotx");
        let trusted_bytes = write_styled_dotx(&trusted_tpl, "TrustedStyle");
        let outside_missing_tpl = outside_dir.join("NonExistentOutside.dotx");

        let host_default_target = default_templates_dir()
            .unwrap_or_else(|| outside_dir.clone())
            .join("HostOnly.dotx");

        // Build a .docx inside read_dir with <w:updateStylesOnOpen/> targeting host default_templates_dir().
        let mut host_doc_pkg = OoxmlPackage::new_blank();
        attach_external_template(&mut host_doc_pkg, &host_default_target.to_string_lossy());
        let host_doc_path = read_dir.join("host_target.docx");
        std::fs::write(&host_doc_path, host_doc_pkg.to_bytes().unwrap()).unwrap();

        // Build a .docx inside read_dir targeting read_dir/Templates/Trusted.dotx.
        let mut trusted_doc_pkg = FormatRegistry::with_builtin_codecs()
            .import_bytes(
                &FormatId::Dotx,
                &trusted_bytes,
                &ImportOptions {
                    source_path: Some(trusted_tpl),
                    ..ImportOptions::default()
                },
            )
            .unwrap()
            .package;
        let mut t_store = TreePackageStore::new(trusted_doc_pkg);
        let _ = t_store.apply_style_op(StyleOp::DeleteStyle {
            style_id: "TrustedStyle".to_owned(),
        });
        trusted_doc_pkg = t_store.snapshot();
        let mut alloc = rocx_store::NodeIdAllocator::new();
        let upd = OoxmlElement {
            id: alloc.alloc(),
            kind: rocx_store::NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: std::sync::Arc::from("updateStylesOnOpen"),
            meta: None,
            attributes: Box::new([]),
            children: Box::new([]),
        };
        upsert_settings_element(&mut trusted_doc_pkg, "updateStylesOnOpen", Some(upd)).unwrap();
        let trusted_doc_path = read_dir.join("trusted_target.docx");
        std::fs::write(&trusted_doc_path, trusted_doc_pkg.to_bytes().unwrap()).unwrap();

        let sandbox = PathSandbox::confined(vec![read_dir.clone()], vec![]);
        let unrestricted = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert_eq!(
            templates_config_from_map(&unrestricted, &Map::new())
                .unwrap()
                .templates_dir,
            default_templates_dir()
        );

        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox,
            ..SessionConfig::default()
        })
        .unwrap();

        // When templatesDir is omitted under confinement, host default_templates_dir() is cleared.
        assert_eq!(
            templates_config_from_map(&session, &Map::new())
                .unwrap()
                .templates_dir,
            None
        );

        // Passing a symlinked templatesDir inside read_roots stores its canonicalized directory path.
        let alias_dir = read_dir.join("AliasTemplates");
        create_dir_link(&templates_dir, &alias_dir);
        let mut alias_map = Map::new();
        alias_map.insert(
            "templatesDir".to_owned(),
            json!(alias_dir.to_string_lossy().into_owned()),
        );
        let resolved_cfg = templates_config_from_map(&session, &alias_map).unwrap();
        let expected_canon =
            strip_verbatim_disk_prefix(std::fs::canonicalize(&templates_dir).unwrap());
        assert_eq!(resolved_cfg.templates_dir, Some(expected_canon));

        // file.newFromTemplate({}) uses embedded default cleanly without touching host templates dir.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("file.newFromTemplate").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(session.requires_save_as());

        // file.open with omitted templatesDir never auto-updates from default_templates_dir().
        let open_host = session
            .execute_command(CommandRequest::new(
                CommandId::new("file.open").unwrap(),
                json!({ "path": host_doc_path.to_string_lossy() }),
            ))
            .unwrap();
        assert_eq!(
            open_host.data["templateUpdate"]["status"],
            "requiresConsent"
        );

        // file.open with confined templatesDir auto-updates from canonicalized Templates dir inside read_roots.
        let open_trusted = session
            .execute_command(CommandRequest::new(
                CommandId::new("file.open").unwrap(),
                json!({
                    "path": trusted_doc_path.to_string_lossy(),
                    "templatesDir": templates_dir.to_string_lossy()
                }),
            ))
            .unwrap();
        assert_eq!(open_trusted.data["templateUpdate"]["status"], "updated");
        assert!(get_style(session.package(), "TrustedStyle").is_some());

        // file.updateAttachedTemplate with omitted templatesDir and missing outside target leaks no oracle.
        let mut oracle_pkg = OoxmlPackage::new_blank();
        attach_external_template(&mut oracle_pkg, &outside_missing_tpl.to_string_lossy());
        let mut oracle_session = EditorSession::from_package(
            oracle_pkg,
            None,
            SessionConfig {
                sandbox: session.sandbox().clone(),
                ..SessionConfig::default()
            },
        )
        .unwrap();
        let unconfirmed = oracle_session
            .execute_command(CommandRequest::new(
                CommandId::new("file.updateAttachedTemplate").unwrap(),
                json!({}),
            ))
            .expect_err("unconfirmed must fail without touching disk");
        assert!(unconfirmed.to_string().contains("explicit confirmation"));

        let confirmed_missing = oracle_session
            .execute_command(CommandRequest::new(
                CommandId::new("file.updateAttachedTemplate").unwrap(),
                json!({ "confirm": true }),
            ))
            .expect_err("confirm=true outside read_roots must return SandboxViolation");
        assert!(
            matches!(confirmed_missing, CommandError::SandboxViolation(_)),
            "expected SandboxViolation, got {confirmed_missing:?}"
        );

        // Symlink inside confined templatesDir pointing outside read_roots fails as SandboxViolation.
        let link_tpl_dir = templates_dir.join("escape_link");
        create_dir_link(&outside_dir, &link_tpl_dir);
        let escape_tpl = link_tpl_dir.join("Secret.dotx");
        let _ = write_styled_dotx(&outside_dir.join("Secret.dotx"), "EscapeStyle");
        let mut link_pkg = OoxmlPackage::new_blank();
        attach_external_template(&mut link_pkg, &escape_tpl.to_string_lossy());
        let mut link_session = EditorSession::from_package(
            link_pkg,
            None,
            SessionConfig {
                sandbox: session.sandbox().clone(),
                ..SessionConfig::default()
            },
        )
        .unwrap();
        let escape_err = link_session
            .execute_command(CommandRequest::new(
                CommandId::new("file.updateAttachedTemplate").unwrap(),
                json!({ "templatesDir": templates_dir.to_string_lossy() }),
            ))
            .expect_err("symlink escape inside templatesDir must reject");
        assert!(
            matches!(escape_err, CommandError::SandboxViolation(_)),
            "expected SandboxViolation, got {escape_err:?}"
        );

        let _ = (WML_NS, ResourceLimits::DEFAULT);
    }

    #[test]
    fn write_document_bytes_revalidates_and_writes_atomically() {
        let root = TempDirGuard::new("atomic_write");
        let write_dir = root.path().join("write");
        let outside_dir = root.path().join("outside");
        std::fs::create_dir_all(&write_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let sandbox = PathSandbox::confined(vec![], vec![write_dir.clone()]);
        let nested_out = write_dir.join("sub/doc.docx");

        let written_1 = write_document_bytes(&sandbox, &nested_out, b"v1").unwrap();
        assert_eq!(std::fs::read(&written_1).unwrap(), b"v1");

        // Second write replaces atomically without leaving sibling .tmp artifacts behind.
        let written_2 = write_document_bytes(&sandbox, &nested_out, b"v2-longer").unwrap();
        assert_eq!(written_1, written_2);
        assert_eq!(std::fs::read(&written_2).unwrap(), b"v2-longer");
        let entries: Vec<_> = std::fs::read_dir(written_2.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["doc.docx".to_owned()]);

        // Directory junction escape inside write_dir rejected.
        let link_dir = write_dir.join("escape_out");
        create_dir_link(&outside_dir, &link_dir);
        let escape_err =
            write_document_bytes(&sandbox, &link_dir.join("evil.docx"), b"x").unwrap_err();
        assert!(matches!(escape_err, CommandError::SandboxViolation(_)));

        // Leaf symlink inside write_dir (when OS permits file symlinks) rejected cleanly.
        let real_inside = write_dir.join("real.docx");
        std::fs::write(&real_inside, b"keep").unwrap();
        let leaf_link = write_dir.join("leaf_link.docx");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&real_inside, &leaf_link).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&real_inside, &leaf_link).is_ok();
        if linked {
            let err = write_document_bytes(&sandbox, &leaf_link, b"overwrite").unwrap_err();
            assert!(matches!(err, CommandError::SandboxViolation(_)));
            assert_eq!(std::fs::read(&real_inside).unwrap(), b"keep");
        }
    }

    fn assert_view_modes(session: &mut EditorSession) {
        for (raw, expected) in [
            ("printLayout", DocumentViewMode::PrintLayout),
            ("webLayout", DocumentViewMode::WebLayout),
            ("draft", DocumentViewMode::Draft),
            ("outline", DocumentViewMode::Outline),
            ("readMode", DocumentViewMode::ReadMode),
            ("printPreview", DocumentViewMode::PrintPreview),
        ] {
            let out = session
                .execute_command(CommandRequest::new(
                    CommandId::new("view.setViewMode").unwrap(),
                    json!({ "mode": raw }),
                ))
                .unwrap();
            assert_eq!(session.view_mode(), expected);
            assert_eq!(out.snapshot.view_mode, expected);
        }
    }

    fn assert_spread_and_hide_whitespace(session: &mut EditorSession) {
        session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setViewMode").unwrap(),
                json!({ "mode": "printLayout" }),
            ))
            .unwrap();
        let hide_cmd = CommandId::new("view.toggleHideWhitespace").unwrap();
        assert!(session.can_execute(&hide_cmd).enabled);

        let hide_on = session
            .execute_command(CommandRequest::new(hide_cmd.clone(), json!({})))
            .unwrap();
        assert!(hide_on.changed);
        assert!(session.hide_whitespace());

        let hide_off = session
            .execute_command(CommandRequest::new(
                hide_cmd.clone(),
                json!({ "hide": false }),
            ))
            .unwrap();
        assert!(hide_off.changed);
        assert!(!session.hide_whitespace());

        for (raw, expected) in [
            ("multiPage", PageSpreadMode::MultiPage),
            ("bookView", PageSpreadMode::BookView),
            ("singlePage", PageSpreadMode::SinglePage),
        ] {
            let out = session
                .execute_command(CommandRequest::new(
                    CommandId::new("view.setPageSpread").unwrap(),
                    json!({ "spread": raw }),
                ))
                .unwrap();
            assert_eq!(session.page_spread_mode(), expected);
            assert_eq!(out.snapshot.page_spread_mode, expected);
            if expected != PageSpreadMode::SinglePage {
                let state = session.can_execute(&hide_cmd);
                assert!(!state.enabled);
                assert_eq!(
                    state.reason_key,
                    Some("disabledReason.hideWhitespacePrintSingleOnly")
                );
                assert!(!state.reason.is_empty() && !state.reason.starts_with("??"));
                let err = session
                    .execute_command(CommandRequest::new(hide_cmd.clone(), json!({})))
                    .unwrap_err();
                assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
            }
        }
    }

    fn assert_preview_split_and_rejections(session: &mut EditorSession) {
        for (raw, expected) in [
            ("single", PrintPreviewGrid::Single),
            ("twoUp", PrintPreviewGrid::TwoUp),
            ("fourUp", PrintPreviewGrid::FourUp),
            ("sixUp", PrintPreviewGrid::SixUp),
            ("bookSpread", PrintPreviewGrid::BookSpread),
        ] {
            let out = session
                .execute_command(CommandRequest::new(
                    CommandId::new("view.setPrintPreviewGrid").unwrap(),
                    json!({ "grid": raw }),
                ))
                .unwrap();
            assert_eq!(session.print_preview_grid(), expected);
            assert_eq!(out.snapshot.print_preview_grid, expected);
        }

        let fs_on = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.toggleFullScreen").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(fs_on.changed && fs_on.snapshot.full_screen && session.full_screen());
        let fs_off = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.toggleFullScreen").unwrap(),
                json!({ "fullScreen": false }),
            ))
            .unwrap();
        assert!(fs_off.changed && !session.full_screen());

        let split_on = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.toggleSplitView").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(split_on.changed && session.split_view());
        assert_eq!(
            session.split_view_mode(),
            rocx_contracts::SplitViewMode::TopBottom
        );

        let sbs_on = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.toggleSplitSideBySide").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert!(sbs_on.changed && session.split_view());
        assert_eq!(
            session.split_view_mode(),
            rocx_contracts::SplitViewMode::SideBySide
        );
        assert!(!super::can_toggle_split_view(session).active);
        assert!(super::can_toggle_split_side_by_side(session).active);
        assert_eq!(
            sbs_on.snapshot.split_view_mode,
            rocx_contracts::SplitViewMode::SideBySide
        );

        let sbs_off = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.toggleSplitSideBySide").unwrap(),
                json!({ "split": false }),
            ))
            .unwrap();
        assert!(sbs_off.changed && !session.split_view());
        assert_eq!(
            session.split_view_mode(),
            rocx_contracts::SplitViewMode::None
        );

        let low = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setSplitRatio").unwrap(),
                json!({ "ratio": 0.05 }),
            ))
            .unwrap();
        assert!((low.snapshot.split_view_ratio - 0.20).abs() < f64::EPSILON);

        let high = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setSplitRatio").unwrap(),
                json!({ "ratio": 0.99 }),
            ))
            .unwrap();
        assert!((high.snapshot.split_view_ratio - 0.80).abs() < f64::EPSILON);

        for bad in [
            ("view.setViewMode", json!({ "mode": "bogusView" })),
            ("view.setPageSpread", json!({ "spread": "bogusSpread" })),
            (
                "view.setPageSpread",
                json!({ "spread": "singlePage", "mode": "multiPage" }),
            ),
            ("view.setPrintPreviewGrid", json!({ "grid": "bogusGrid" })),
            ("view.setSplitRatio", json!({ "ratio": f64::NAN })),
            ("view.setSplitRatio", json!({ "ratio": 0.3, "value": 0.6 })),
            ("view.toggleSplitSideBySide", json!({ "bogus": true })),
        ] {
            let err = session
                .execute_command(CommandRequest::new(CommandId::new(bad.0).unwrap(), bad.1))
                .unwrap_err();
            assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
        }
        assert!(session.set_split_view_ratio(f64::NAN).is_err());
        assert!(session.set_split_view_ratio(f64::INFINITY).is_err());
    }

    #[test]
    fn view_mode_spread_split_and_preview_commands_validate_and_update_session() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert_eq!(session.view_mode(), DocumentViewMode::PrintLayout);
        assert_eq!(session.page_spread_mode(), PageSpreadMode::SinglePage);
        assert!(!session.hide_whitespace());
        assert!(!session.full_screen());
        assert!(!session.split_view());
        assert!((session.split_view_ratio() - 0.5).abs() < f64::EPSILON);
        assert_eq!(session.print_preview_grid(), PrintPreviewGrid::Single);

        assert_view_modes(&mut session);
        assert_spread_and_hide_whitespace(&mut session);
        assert_preview_split_and_rejections(&mut session);
    }

    #[test]
    fn session_view_mode_layout_and_pdf_print_isolation() {
        let dir = TempDirGuard::new("view_mode_pdf");
        let sandbox = PathSandbox::confined(
            vec![dir.path().to_path_buf()],
            vec![dir.path().to_path_buf()],
        );
        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox,
            ..SessionConfig::default()
        })
        .unwrap();

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Page one text" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertPageBreak").unwrap(),
                json!({}),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Page two text" }),
            ))
            .unwrap();

        let print_pdf_path = dir.path().join("print.pdf");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("file.export").unwrap(),
                json!({ "path": print_pdf_path.to_string_lossy(), "format": "pdf" }),
            ))
            .unwrap();
        let print_pdf_bytes = std::fs::read(&print_pdf_path).unwrap();
        assert_eq!(session.ensure_layout().unwrap().total_pages(), 2);

        // Switch to WebLayout and apply viewport width + float jitter guard.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setViewMode").unwrap(),
                json!({ "mode": "webLayout" }),
            ))
            .unwrap();
        assert!(session.cached_layout().is_none());
        session.set_viewport_width_pt(Some(450.0));
        let web_layout = session.ensure_layout().unwrap();
        assert_eq!(web_layout.view_mode, DocumentViewMode::WebLayout);
        assert_eq!(web_layout.viewport_width_pt, Some(450));
        assert_eq!(web_layout.total_pages(), 1);

        // Jitter within integer rounding preserves cached layout; real resize invalidates it.
        session.set_viewport_width_pt(Some(450.4));
        assert!(session.cached_layout().is_some());
        session.set_viewport_width_pt(Some(800.0));
        assert!(session.cached_layout().is_none());
        assert_eq!(
            session.ensure_layout().unwrap().viewport_width_pt,
            Some(800)
        );

        // PDF export in WebLayout produces identical PrintLayout PDF bytes and preserves WebLayout.
        let web_pdf_path = dir.path().join("web_mode.pdf");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("file.export").unwrap(),
                json!({ "path": web_pdf_path.to_string_lossy(), "format": "pdf" }),
            ))
            .unwrap();
        assert_eq!(std::fs::read(&web_pdf_path).unwrap(), print_pdf_bytes);
        assert_eq!(session.view_mode(), DocumentViewMode::WebLayout);
        assert_eq!(session.ensure_layout().unwrap().total_pages(), 1);

        // Switch to Draft and verify single-sheet layout while print layout stays 2 pages.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setViewMode").unwrap(),
                json!({ "mode": "draft" }),
            ))
            .unwrap();
        assert!(session.cached_layout().is_none());
        let draft_layout = session.ensure_layout().unwrap();
        assert_eq!(draft_layout.view_mode, DocumentViewMode::Draft);
        assert_eq!(draft_layout.total_pages(), 1);
        let print_snap = session.ensure_print_layout_arc().unwrap();
        assert_eq!(print_snap.view_mode, DocumentViewMode::PrintLayout);
        assert_eq!(print_snap.total_pages(), 2);
    }

    #[test]
    fn view_print_preview_command_enters_preview_with_print_layout_even_from_web_or_draft() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Page one" }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertPageBreak").unwrap(),
                json!({}),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Page two" }),
            ))
            .unwrap();

        // Enter WebLayout (continuous 1-page flow), then enter PrintPreview via view.printPreview.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setViewMode").unwrap(),
                json!({ "mode": "webLayout" }),
            ))
            .unwrap();
        session.set_viewport_width_pt(Some(800.0));
        assert_eq!(session.ensure_layout().unwrap().total_pages(), 1);

        let cmd = CommandId::new("view.printPreview").unwrap();
        let avail_before = session.can_execute(&cmd);
        assert!(avail_before.enabled);
        assert!(!avail_before.active);

        let res = session
            .execute_command(CommandRequest::new(cmd.clone(), json!({})))
            .unwrap();
        assert!(res.changed);
        assert_eq!(session.view_mode(), DocumentViewMode::PrintPreview);
        assert!(session.can_execute(&cmd).active);

        let preview_layout = session.ensure_layout().unwrap();
        assert_eq!(preview_layout.view_mode, DocumentViewMode::PrintLayout);
        assert_eq!(preview_layout.total_pages(), 2);
        assert_eq!(preview_layout.viewport_width_pt, None);

        let err = session
            .execute_command(CommandRequest::new(cmd, json!({ "unexpected": 1 })))
            .expect_err("unknown params must fail");
        assert_eq!(
            err.control_error_code(),
            rocx_contracts::ControlErrorCode::BadRequest
        );
    }

    #[test]
    fn m14_visual_aid_and_theme_commands_roundtrip_and_validate_inputs() {
        use rocx_contracts::{GridConfig, UiThemePreference};

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert_eq!(session.ui_theme_preference(), UiThemePreference::System);
        assert!(!session.dark_canvas());
        assert!(!session.show_gridlines());
        assert!(!session.snap_to_grid());
        assert!(!session.show_baseline_grid());
        assert!(!session.show_boundaries());
        assert_eq!(session.grid_config(), GridConfig::default());

        for (raw, expected) in [
            ("light", UiThemePreference::Light),
            ("dark", UiThemePreference::Dark),
            ("highContrastDark", UiThemePreference::HighContrastDark),
            ("system", UiThemePreference::System),
        ] {
            let outcome = session
                .execute_command(CommandRequest::new(
                    CommandId::new("view.setTheme").unwrap(),
                    json!({ "theme": raw }),
                ))
                .unwrap();
            assert_eq!(session.ui_theme_preference(), expected);
            assert_eq!(outcome.snapshot.ui_theme_preference, expected);
        }

        for (cmd_name, key, get_flag) in [
            (
                "view.toggleDarkCanvas",
                "darkCanvas",
                EditorSession::dark_canvas as fn(&EditorSession) -> bool,
            ),
            (
                "view.toggleGridlines",
                "showGridlines",
                EditorSession::show_gridlines as fn(&EditorSession) -> bool,
            ),
            (
                "view.toggleSnapToGrid",
                "snapToGrid",
                EditorSession::snap_to_grid as fn(&EditorSession) -> bool,
            ),
            (
                "view.toggleBaselineGrid",
                "showBaselineGrid",
                EditorSession::show_baseline_grid as fn(&EditorSession) -> bool,
            ),
            (
                "view.toggleBoundaries",
                "showBoundaries",
                EditorSession::show_boundaries as fn(&EditorSession) -> bool,
            ),
        ] {
            let cmd = CommandId::new(cmd_name).unwrap();
            assert!(!session.can_execute(&cmd).active);
            let toggled = session
                .execute_command(CommandRequest::new(cmd.clone(), json!({})))
                .unwrap();
            assert!(toggled.changed);
            assert!(get_flag(&session));
            assert!(session.can_execute(&cmd).active);
            assert_eq!(toggled.data[key], json!(true));

            let explicit_off = session
                .execute_command(CommandRequest::new(cmd.clone(), json!({ key: false })))
                .unwrap();
            assert!(explicit_off.changed);
            assert!(!get_flag(&session));
            assert!(!session.can_execute(&cmd).active);
        }

        let grid_res = session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setGridConfig").unwrap(),
                json!({ "gridSpacingPt": 24.0, "baselineStepPt": 16.0 }),
            ))
            .unwrap();
        assert!(grid_res.changed);
        assert_eq!(
            session.grid_config(),
            GridConfig {
                grid_spacing_pt: 24.0,
                baseline_step_pt: 16.0,
            }
        );
        assert_eq!(grid_res.snapshot.grid_config, session.grid_config());

        for bad in [
            ("view.setTheme", json!({ "theme": "neon" })),
            ("view.setTheme", json!({ "theme": "dark", "mode": "light" })),
            ("view.setTheme", json!({ "theme": "dark", "extra": true })),
            ("view.toggleDarkCanvas", json!({ "unknown": true })),
            ("view.toggleGridlines", json!({ "unknown": true })),
            ("view.toggleSnapToGrid", json!({ "unknown": true })),
            ("view.toggleBaselineGrid", json!({ "unknown": true })),
            ("view.toggleBoundaries", json!({ "unknown": true })),
            ("view.setGridConfig", json!({})),
            ("view.setGridConfig", json!({ "gridSpacingPt": 3.9 })),
            ("view.setGridConfig", json!({ "gridSpacingPt": 144.1 })),
            ("view.setGridConfig", json!({ "baselineStepPt": -1.0 })),
            ("view.setGridConfig", json!({ "baselineStepPt": f64::NAN })),
            (
                "view.setGridConfig",
                json!({ "gridSpacingPt": 18.0, "extra": 1 }),
            ),
        ] {
            let err = session
                .execute_command(CommandRequest::new(
                    CommandId::new(bad.0).unwrap(),
                    bad.1.clone(),
                ))
                .expect_err("invalid M14 view params must reject");
            assert_eq!(
                err.control_error_code(),
                rocx_contracts::ControlErrorCode::BadRequest,
                "expected BadRequest for {bad:?}"
            );
        }
    }

    #[test]
    fn m20_codec_export_open_loss_and_print_commands_round_trip() {
        let dir = TempDirGuard::new("m20_codecs_print");
        let work_dir = dir.path().join("work");
        std::fs::create_dir_all(&work_dir).expect("create work dir");

        assert_eq!(
            EditorSession::infer_format_from_path(Path::new("a.rtf")),
            Some(FormatId::Rtf)
        );
        assert_eq!(
            EditorSession::infer_format_from_path(Path::new("a.txt")),
            Some(FormatId::PlainText)
        );
        assert_eq!(
            EditorSession::infer_format_from_path(Path::new("a.html")),
            Some(FormatId::Html)
        );
        assert_eq!(
            EditorSession::infer_format_from_path(Path::new("a.htm")),
            Some(FormatId::Html)
        );
        assert_eq!(
            EditorSession::infer_format_from_path(Path::new("a.epub")),
            Some(FormatId::Epub)
        );

        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
            ..SessionConfig::default()
        })
        .expect("sandboxed session");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Interoperability sample" }),
            ))
            .expect("insert text");

        let loss = session.inspect_export_loss(&FormatId::PlainText);
        assert_eq!(loss.format, FormatId::PlainText);

        for (ext, expected_fmt) in [
            ("rtf", FormatId::Rtf),
            ("txt", FormatId::PlainText),
            ("html", FormatId::Html),
            ("htm", FormatId::Html),
            ("epub", FormatId::Epub),
        ] {
            let out_path = work_dir.join(format!("sample.{ext}"));
            let exp = session
                .execute_command(CommandRequest::new(
                    CommandId::new("file.export").unwrap(),
                    json!({ "path": out_path.to_string_lossy() }),
                ))
                .expect("file.export by extension");
            assert!(exp.data["bytes"].as_u64().unwrap_or(0) > 0);
            assert!(out_path.exists());

            session
                .execute_command(CommandRequest::new(
                    CommandId::new("redact.addRect").unwrap(),
                    json!({
                        "pageIndex": 0,
                        "xPt": 10.0,
                        "yPt": 10.0,
                        "widthPt": 20.0,
                        "heightPt": 10.0
                    }),
                ))
                .expect("add mark before open");
            assert!(!session.redaction_marks().is_empty());

            session
                .execute_command(CommandRequest::new(
                    CommandId::new("file.open").unwrap(),
                    json!({ "path": out_path.to_string_lossy() }),
                ))
                .expect("file.open lossy codec");
            assert!(session.redaction_marks().is_empty());
            assert!(session.lifecycle().source_path.is_none());
            assert!(session.lifecycle().lossy_source);
            assert!(session.requires_save_as());
            assert_eq!(session.lifecycle().opened_format, expected_fmt);
        }

        let printers = session
            .execute_command(CommandRequest::new(
                CommandId::new("print.listPrinters").unwrap(),
                json!({}),
            ))
            .expect("print.listPrinters");
        let list = printers.data["printers"]
            .as_array()
            .expect("printers array");
        assert!(!list.is_empty());
        assert!(!list[0]["name"].as_str().unwrap_or("").is_empty());

        let plan = session
            .execute_command(CommandRequest::new(
                CommandId::new("print.planJob").unwrap(),
                json!({
                    "printerName": "Office LaserJet",
                    "tray": "Tray1",
                    "duplex": "longEdge",
                    "colorMode": "grayscale",
                    "commentsMode": "inMargins",
                    "rangeSpec": "1",
                    "parity": "all",
                    "copies": 2,
                    "collate": true,
                    "imposition": "single"
                }),
            ))
            .expect("print.planJob");
        assert_eq!(plan.data["valid"], json!(true));
        assert_eq!(plan.data["plannedPageCount"], json!(2));

        for bad_print in [
            json!({ "printerName": "Evil; rm -rf /" }),
            json!({ "tray": "-oPageSize=A4" }),
            json!({ "printerName": "P`whoami`" }),
            json!({ "duplex": "quad" }),
            json!({ "colorMode": "neon" }),
            json!({ "commentsMode": "floating" }),
            json!({ "copies": 0 }),
        ] {
            let err = session
                .execute_command(CommandRequest::new(
                    CommandId::new("print.planJob").unwrap(),
                    bad_print,
                ))
                .expect_err("hostile or invalid print config must reject");
            assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
        }
    }

    #[test]
    fn m20_edge_cases_direct_session_io_sandbox_and_print_imposition() {
        let dir = TempDirGuard::new("m20_io_edge");
        let allowed_dir = dir.path().join("allowed");
        let outside_dir = dir.path().join("outside");
        std::fs::create_dir_all(&allowed_dir).expect("create allowed");
        std::fs::create_dir_all(&outside_dir).expect("create outside");

        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(vec![allowed_dir.clone()], vec![allowed_dir.clone()]),
            ..SessionConfig::default()
        })
        .expect("sandboxed session");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Edge case export text" }),
            ))
            .expect("insert text");

        let direct_rtf = allowed_dir.join("direct.rtf");
        let written = session
            .export_to_path_with_format(&direct_rtf, FormatId::Rtf)
            .expect("direct export_to_path_with_format");
        assert!(written.exists());
        let warnings = session.open_file(&direct_rtf).expect("direct open_file");
        let _ = warnings;
        assert!(session.lifecycle().lossy_source);
        assert!(session.lifecycle().source_path.is_none());
        assert_eq!(session.lifecycle().opened_format, FormatId::Rtf);

        let escape_out = outside_dir.join("escape.html");
        let exp_err = session
            .execute_command(CommandRequest::new(
                CommandId::new("file.export").unwrap(),
                json!({ "path": escape_out.to_string_lossy(), "format": "html" }),
            ))
            .expect_err("sandbox must reject escape export");
        assert_eq!(exp_err.control_error_code(), ControlErrorCode::Rejected);

        std::fs::write(&escape_out, b"<p>outside</p>").expect("write outside html");
        let open_err = session
            .execute_command(CommandRequest::new(
                CommandId::new("file.open").unwrap(),
                json!({ "path": escape_out.to_string_lossy() }),
            ))
            .expect_err("sandbox must reject escape open");
        assert_eq!(open_err.control_error_code(), ControlErrorCode::Rejected);

        let refreshed = session
            .execute_command(CommandRequest::new(
                CommandId::new("print.listPrinters").unwrap(),
                json!({ "refresh": true }),
            ))
            .expect("print.listPrinters refresh");
        assert!(refreshed.data["printers"].is_array());

        let one_page_even_err = session
            .execute_command(CommandRequest::new(
                CommandId::new("print.planJob").unwrap(),
                json!({ "parity": "evenOnly" }),
            ))
            .expect_err("evenOnly on 1-page document must reject");
        assert_eq!(
            one_page_even_err.control_error_code(),
            ControlErrorCode::BadRequest
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertPageBreak").unwrap(),
                json!({}),
            ))
            .expect("insert page break");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Second page body" }),
            ))
            .expect("insert page 2 text");

        for req in [
            json!({ "parity": "oddOnly", "imposition": "4up" }),
            json!({
                "parity": "evenOnly",
                "imposition": { "mode": "nUp", "pagesPerSheet": 6, "order": "topToBottomLeftToRight", "drawBorders": true }
            }),
            json!({ "imposition": "booklet" }),
            json!({ "imposition": { "mode": "booklet", "binding": "right", "drawFoldMarks": false } }),
        ] {
            let ok = session
                .execute_command(CommandRequest::new(
                    CommandId::new("print.planJob").unwrap(),
                    req,
                ))
                .expect("valid print imposition/parity");
            assert_eq!(ok.data["valid"], json!(true));
        }

        for bad in [
            json!({ "parity": "diagonal" }),
            json!({ "imposition": "99up" }),
            json!({ "imposition": { "mode": "nUp", "pagesPerSheet": 3 } }),
            json!({ "imposition": { "mode": "booklet", "binding": "top" } }),
        ] {
            let err = session
                .execute_command(CommandRequest::new(
                    CommandId::new("print.planJob").unwrap(),
                    bad,
                ))
                .expect_err("invalid imposition/parity rejected");
            assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
        }
    }

    fn set_editor_mode_test_cmd(
        session: &mut EditorSession,
        mode: &str,
    ) -> Result<bool, crate::error::CommandError> {
        session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setEditorMode").unwrap(),
                json!({ "mode": mode }),
            ))
            .map(|out| out.changed)
    }

    #[test]
    fn view_set_editor_mode_viewing_blocks_mutations_without_dirtying() {
        use rocx_contracts::EditorMode;
        use rocx_store::read_document_protection;

        use crate::session::SessionConfig;

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert_eq!(session.editor_mode(), EditorMode::Editing);
        assert!(!session.snapshot().dirty);

        assert!(set_editor_mode_test_cmd(&mut session, "viewing").expect("switch to viewing"));
        assert_eq!(session.editor_mode(), EditorMode::Viewing);
        assert_eq!(session.snapshot().editor_mode, EditorMode::Viewing);
        assert!(!session.snapshot().dirty);
        assert!(!read_document_protection(session.package()).enforced);

        for blocked_cmd in [
            "edit.insertText",
            "text.bold",
            "doc.replace",
            "comment.create",
            "review.toggleTrackChanges",
        ] {
            let can = session.can_execute(&CommandId::new(blocked_cmd).unwrap());
            assert!(!can.enabled, "{blocked_cmd} must be disabled in Viewing");
            assert_eq!(can.reason_key, Some("disabledReason.viewing"));
            let err = session
                .execute_command(CommandRequest::new(
                    CommandId::new(blocked_cmd).unwrap(),
                    json!({}),
                ))
                .expect_err("mutation rejected in Viewing");
            assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
        }

        assert!(
            session
                .can_execute(&CommandId::new("doc.find").unwrap())
                .enabled
        );
        assert!(set_editor_mode_test_cmd(&mut session, "editing").expect("back to editing"));
        assert_eq!(session.editor_mode(), EditorMode::Editing);
        assert!(!session.snapshot().dirty);
        assert!(
            session
                .can_execute(&CommandId::new("edit.insertText").unwrap())
                .enabled
        );

        session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setViewMode").unwrap(),
                json!({ "mode": "readMode" }),
            ))
            .unwrap();
        set_editor_mode_test_cmd(&mut session, "editing").unwrap();
        assert_eq!(session.view_mode(), DocumentViewMode::PrintLayout);
    }

    #[test]
    fn view_set_editor_mode_reviewing_toggles_tracking_and_preserves_across_viewing() {
        use rocx_contracts::{EditorMode, MarkupViewMode};

        use crate::session::SessionConfig;

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session.set_markup_mode(MarkupViewMode::NoMarkup);
        session
            .execute_command(CommandRequest::new(
                CommandId::new("view.setViewMode").unwrap(),
                json!({ "mode": "readMode" }),
            ))
            .unwrap();

        assert!(set_editor_mode_test_cmd(&mut session, "reviewing").expect("switch to reviewing"));
        assert_eq!(session.editor_mode(), EditorMode::Reviewing);
        assert!(session.snapshot().track_revisions);
        assert_eq!(session.markup_mode(), MarkupViewMode::SimpleMarkup);
        assert_eq!(session.view_mode(), DocumentViewMode::PrintLayout);

        let rev_before = session.snapshot().revision;
        set_editor_mode_test_cmd(&mut session, "viewing").unwrap();
        assert_eq!(session.snapshot().revision, rev_before);
        assert_eq!(session.editor_mode(), EditorMode::Viewing);

        set_editor_mode_test_cmd(&mut session, "reviewing").unwrap();
        assert_eq!(session.snapshot().revision, rev_before);
        assert_eq!(session.editor_mode(), EditorMode::Reviewing);
        assert!(session.snapshot().track_revisions);

        set_editor_mode_test_cmd(&mut session, "editing").unwrap();
        assert_eq!(session.editor_mode(), EditorMode::Editing);
        assert!(!session.snapshot().track_revisions);
    }

    #[test]
    fn view_set_editor_mode_respects_document_protection_and_rejects_bad_requests() {
        use rocx_contracts::EditorMode;

        use crate::session::SessionConfig;

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                json!({ "edit": "readOnly", "enforcement": true }),
            ))
            .unwrap();
        assert_eq!(session.editor_mode(), EditorMode::Viewing);
        for target in ["editing", "reviewing"] {
            let err = set_editor_mode_test_cmd(&mut session, target)
                .expect_err("readOnly rejects Editing/Reviewing");
            assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
        }

        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                json!({ "edit": "none", "enforcement": false }),
            ))
            .unwrap();
        assert_eq!(session.editor_mode(), EditorMode::Editing);
        assert!(!session.is_viewing_mode());

        session
            .execute_command(CommandRequest::new(
                CommandId::new("review.setDocumentProtection").unwrap(),
                json!({ "edit": "trackedChanges", "enforcement": true }),
            ))
            .unwrap();
        assert_eq!(session.editor_mode(), EditorMode::Reviewing);
        let err_edit = set_editor_mode_test_cmd(&mut session, "editing")
            .expect_err("trackedChanges rejects Editing");
        assert_eq!(err_edit.control_error_code(), ControlErrorCode::Rejected);
        set_editor_mode_test_cmd(&mut session, "viewing").unwrap();
        assert_eq!(session.editor_mode(), EditorMode::Viewing);
        set_editor_mode_test_cmd(&mut session, "reviewing").unwrap();
        assert_eq!(session.editor_mode(), EditorMode::Reviewing);

        for bad in [
            json!({}),
            json!({ "mode": "bogus" }),
            json!({ "mode": "editing", "extra": true }),
            json!({ "mode": 123 }),
        ] {
            let err = session
                .execute_command(CommandRequest::new(
                    CommandId::new("view.setEditorMode").unwrap(),
                    bad,
                ))
                .expect_err("invalid mode payload rejected");
            assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
        }
    }

    #[test]
    fn doc_set_default_tab_stop_updates_settings_and_rejects_invalid() {
        let pkg = OoxmlPackage::new_blank();
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let cmd_id = CommandId::new("doc.setDefaultTabStop").unwrap();

        let res = session
            .execute_command(CommandRequest::new(cmd_id.clone(), json!({ "pt": 18.0 })))
            .expect("set default tab stop in pt");
        assert_eq!(res.data["twips"], 360);
        assert_eq!(
            rocx_store::read_default_tab_stop_twips(session.package()),
            Some(360)
        );

        let res_tw = session
            .execute_command(CommandRequest::new(cmd_id.clone(), json!({ "twips": 720 })))
            .expect("set default tab stop in twips");
        assert_eq!(res_tw.data["twips"], 720);
        assert_eq!(
            rocx_store::read_default_tab_stop_twips(session.package()),
            Some(720)
        );

        for bad in [
            json!({}),
            json!({ "twips": 0 }),
            json!({ "pt": 2000.0 }),
            json!({ "twips": 360, "pt": 18.0 }),
        ] {
            assert!(
                session
                    .execute_command(CommandRequest::new(cmd_id.clone(), bad))
                    .is_err()
            );
        }
    }

    #[test]
    fn doc_properties_supports_first_page_number_and_custom_properties_roundtrip() {
        let pkg = OoxmlPackage::new_blank();
        let mut session =
            EditorSession::from_package(pkg, None, SessionConfig::default()).expect("session");
        let get_id = CommandId::new("doc.getProperties").unwrap();
        let set_id = CommandId::new("doc.setProperties").unwrap();

        let initial = session
            .execute_command(CommandRequest::new(get_id.clone(), json!({})))
            .expect("get initial");
        assert!(initial.data["firstPageNumber"].is_null());
        assert_eq!(initial.data["custom"].as_array().unwrap().len(), 0);

        let updated = session
            .execute_command(CommandRequest::new(
                set_id.clone(),
                json!({
                    "firstPageNumber": 6,
                    "custom": [
                        { "name": "Owner", "propType": "text", "value": "Ada" },
                        { "name": "Build", "propType": "number", "value": "7" },
                        { "name": "Approved", "propType": "boolean", "value": "true" },
                        { "name": "ReleaseDate", "propType": "date", "value": "2026-04-12" }
                    ]
                }),
            ))
            .expect("set custom + firstPageNumber");
        assert_eq!(updated.data["firstPageNumber"], 6);
        assert_eq!(updated.data["custom"].as_array().unwrap().len(), 4);

        let reread = session
            .execute_command(CommandRequest::new(get_id.clone(), json!({})))
            .expect("get updated");
        assert_eq!(reread.data["firstPageNumber"], 6);
        assert_eq!(reread.data["custom"][0]["name"], "Owner");

        let cleared = session
            .execute_command(CommandRequest::new(
                set_id.clone(),
                json!({ "firstPageNumber": null, "custom": [] }),
            ))
            .expect("clear firstPageNumber and custom");
        assert!(cleared.data["firstPageNumber"].is_null());
        assert_eq!(cleared.data["custom"].as_array().unwrap().len(), 0);

        for bad in [
            json!({ "firstPageNumber": 0 }),
            json!({ "firstPageNumber": 10001 }),
            json!({ "firstPageNumber": "six" }),
            json!({ "custom": [{ "name": "Dup", "propType": "text", "value": "1" }, { "name": "dup", "propType": "text", "value": "2" }] }),
        ] {
            assert!(
                session
                    .execute_command(CommandRequest::new(set_id.clone(), bad))
                    .is_err()
            );
        }
    }

    #[test]
    fn file_open_elevated_sandbox_tier_applies_elevated_xml_node_limit() {
        let root = TempDirGuard::new("elevated_open");
        let docx_path = root.path().join("sample.docx");
        let blank_bytes = EditorSession::new_blank(SessionConfig::default())
            .unwrap()
            .package()
            .to_bytes()
            .unwrap();
        std::fs::write(&docx_path, &blank_bytes).unwrap();

        let tight_limits = rocx_contracts::ResourceLimits {
            max_xml_nodes: 5,
            ..rocx_contracts::ResourceLimits::DEFAULT
        };
        let mut session = EditorSession::new_blank(SessionConfig {
            resource_limits: tight_limits,
            sandbox: crate::sandbox::PathSandbox::confined(
                vec![root.path().to_path_buf()],
                vec![root.path().to_path_buf()],
            ),
            ..SessionConfig::default()
        })
        .unwrap();

        let open_id = CommandId::new("file.open").unwrap();
        let std_err = session
            .execute_command(CommandRequest::new(
                open_id.clone(),
                json!({ "path": docx_path.to_string_lossy(), "sandboxTier": "standard" }),
            ))
            .expect_err("standard tier with tight max_xml_nodes must fail");
        assert!(matches!(
            std_err,
            CommandError::Io(rocx_io::IoError::LimitExceeded(_))
                | CommandError::Engine(rocx_contracts::EngineError::ResourceLimitExceeded(_))
        ));

        let ok = session
            .execute_command(CommandRequest::new(
                open_id,
                json!({ "path": docx_path.to_string_lossy(), "sandboxTier": "elevated" }),
            ))
            .expect("elevated tier must apply ResourceLimits::ELEVATED.max_xml_nodes");
        assert!(ok.changed);
    }

    #[test]
    fn hwpx_save_as_export_open_and_loss_commands_round_trip() {
        assert_eq!(
            EditorSession::infer_format_from_path(Path::new("report.hwpx")),
            Some(FormatId::Hwpx)
        );
        assert_eq!(
            super::parse_import_format("HWPX").unwrap(),
            FormatId::Hwpx
        );
        assert_eq!(
            super::parse_export_format("hwpx").unwrap(),
            FormatId::Hwpx
        );

        let dir = TempDirGuard::new("hwpx_io_ops");
        let work_dir = dir.path().join("work");
        std::fs::create_dir_all(&work_dir).expect("create work dir");

        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
            ..SessionConfig::default()
        })
        .expect("sandboxed session");
        session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "한컴 한글 HWPX 테스트" }),
            ))
            .expect("insert Korean text");

        let exported_path = work_dir.join("export.hwpx");
        let exp = session
            .execute_command(CommandRequest::new(
                CommandId::new("file.export").unwrap(),
                json!({ "path": exported_path.to_string_lossy() }),
            ))
            .expect("file.export hwpx");
        assert!(exp.data["bytes"].as_u64().unwrap_or(0) > 0);
        assert!(exported_path.exists());

        let loss = session
            .execute_command(CommandRequest::new(
                CommandId::new("file.inspectExportLoss").unwrap(),
                json!({ "format": "hwpx" }),
            ))
            .expect("file.inspectExportLoss hwpx");
        assert_eq!(loss.data["format"], "hwpx");

        let saved_path = work_dir.join("saved.hwpx");
        let saved = session
            .execute_command(CommandRequest::new(
                CommandId::new("file.saveAs").unwrap(),
                json!({ "path": saved_path.to_string_lossy() }),
            ))
            .expect("file.saveAs hwpx");
        assert!(saved.data["path"].as_str().is_some_and(|p| p.ends_with("saved.hwpx")));
        assert!(saved_path.exists());
        assert!(!session.requires_save_as());
        assert_eq!(session.lifecycle().opened_format, FormatId::Hwpx);

        session
            .execute_command(CommandRequest::new(
                CommandId::new("file.open").unwrap(),
                json!({ "path": exported_path.to_string_lossy() }),
            ))
            .expect("file.open hwpx");
        assert_eq!(session.lifecycle().opened_format, FormatId::Hwpx);
        assert!(!session.requires_save_as());
    }

    #[test]
    fn file_open_as_copy_leaves_document_untitled_and_unbound_across_formats() {
        let dir = TempDirGuard::new("open_as_copy_ops");
        let work_dir = dir.path().join("work");
        std::fs::create_dir_all(&work_dir).expect("create work dir");

        let mut writer = EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
            ..SessionConfig::default()
        })
        .expect("writer session");
        writer
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Copy source body text" }),
            ))
            .expect("insert text");

        let docx_path = work_dir.join("source.docx");
        writer
            .execute_command(CommandRequest::new(
                CommandId::new("file.saveAs").unwrap(),
                json!({ "path": docx_path.to_string_lossy() }),
            ))
            .expect("save docx");

        let odt_path = work_dir.join("source.odt");
        writer
            .execute_command(CommandRequest::new(
                CommandId::new("file.export").unwrap(),
                json!({ "path": odt_path.to_string_lossy() }),
            ))
            .expect("export odt");

        let md_path = work_dir.join("source.md");
        std::fs::write(&md_path, "# Copy Heading\n\nMarkdown copy text\n").expect("write md");

        let mut reader = EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(vec![work_dir.clone()], vec![work_dir.clone()]),
            ..SessionConfig::default()
        })
        .expect("reader session");

        for path in [&docx_path, &odt_path, &md_path] {
            reader
                .execute_command(CommandRequest::new(
                    CommandId::new("file.open").unwrap(),
                    json!({
                        "path": path.to_string_lossy(),
                        "openAsCopy": true
                    }),
                ))
                .expect("open as copy");
            assert_eq!(reader.lifecycle().source_path, None);
            assert_eq!(reader.lifecycle().display_name, None);
            assert!(reader.requires_save_as());

            let save_err = reader
                .execute_command(CommandRequest::new(
                    CommandId::new("file.save").unwrap(),
                    json!({}),
                ))
                .expect_err("direct save on untitled copy must be rejected");
            assert!(matches!(save_err, CommandError::Rejected(_)));
        }

        let summary = crate::session::compute_package_text_summary(reader.package());
        assert!(summary.word_count >= 3);
    }
}
