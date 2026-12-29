use super::{
    BookletBinding, CommandError, DuplexMode, EditorSession, FormatId, ImportOptions,
    ImpositionMode, Instant, IoError, Locale, NUpCount, NUpOrder, OoxmlPackage, OsPrinterDiscovery,
    PRINTER_CACHE_TTL, PRINTER_DISCOVERY_CACHE, PackageKind, Path, PathBuf, PathSandbox,
    PrintColorMode, PrintCommentsMode, PrintJobConfig, PrintParity, PrintPipelineConfig,
    PrinterCapabilityInfo, PrinterDiscoveryProvider, StoreRejection, TemplateOpenMode,
    TemplateTargetPolicy, Value, apply_attached_template_opt, booklet_sheet_pairs,
    build_print_plan, enabled_state, infer_export_format, is_xml_safe, json,
    load_or_default_normal_template_for_lang, new_document_from_template, obj_or_empty, opt_bool,
    opt_str, opt_u32, parse_export_format, parse_import_format, read_bounded_file,
    reject_unknown_keys, req_str, resolve_read_str, resolve_write_str, serialize_template_outcome,
    templates_config_from_map, validate_printer_identifier,
};

pub(super) fn can_always(_session: &EditorSession) -> super::super::CanExecuteState {
    enabled_state(false)
}

pub(super) fn exec_new_blank(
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
pub(super) fn exec_new_from_template(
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

pub(super) fn parse_template_open_mode(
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

pub(super) fn parse_sandbox_policy(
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
pub(super) fn exec_open(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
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
pub(super) fn exec_save(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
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
pub(super) fn exec_save_as(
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
pub(super) fn exec_export(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let raw_path = req_str(map, "path")?;
    let early_path = resolve_write_str(session, raw_path)?;
    let fmt = match opt_str(map, "format")? {
        Some(raw) => parse_export_format(raw)?,
        None => infer_export_format(&early_path)?,
    };
    let raw_target = Path::new(raw_path.trim());
    let (written_path, byte_len, page_count, diagnostics) = session
        .export_to_path_with_format_diagnostics(
            raw_target,
            fmt,
            opt_bool(map, "replaceExisting")?.unwrap_or(true),
        )?;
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

pub(super) fn exec_inspect_export_loss(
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

pub(super) fn serialize_printer_info(info: &PrinterCapabilityInfo) -> Value {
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

pub(super) fn cached_or_discover_printers(force_refresh: bool) -> Vec<PrinterCapabilityInfo> {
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

pub(super) fn exec_print_list_printers(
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

pub(super) fn exec_print_plan_job(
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

pub(super) fn parse_print_pipeline_config(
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

pub(super) fn parse_print_parity(raw: &str) -> Result<(PrintParity, &'static str), CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "all" => Ok((PrintParity::All, "all")),
        "odd" | "oddonly" | "odd_only" | "odd-only" => Ok((PrintParity::OddOnly, "oddOnly")),
        "even" | "evenonly" | "even_only" | "even-only" => Ok((PrintParity::EvenOnly, "evenOnly")),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported print parity `{raw}`"
        ))),
    }
}

pub(super) fn parse_print_imposition(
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

pub(super) fn parse_print_imposition_object(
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

pub(super) fn parse_nup_count(count: u32) -> Result<NUpCount, CommandError> {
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

pub(super) fn parse_nup_order(raw: &str) -> Result<NUpOrder, CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "lefttorighttoptobottom" | "ltr_ttb" => Ok(NUpOrder::LeftToRightTopToBottom),
        "toptobottomlefttoright" | "ttb_ltr" => Ok(NUpOrder::TopToBottomLeftToRight),
        "righttolefttoptobottom" | "rtl_ttb" => Ok(NUpOrder::RightToLeftTopToBottom),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported N-up order `{raw}`"
        ))),
    }
}

pub(super) fn parse_booklet_binding(raw: &str) -> Result<BookletBinding, CommandError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "left" => Ok(BookletBinding::Left),
        "right" => Ok(BookletBinding::Right),
        _ => Err(CommandError::BadRequest(format!(
            "unsupported booklet binding `{raw}`"
        ))),
    }
}

pub(super) fn compute_print_sheet_count(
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

pub(super) fn exec_set_locale(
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

pub(super) fn resolve_trusted_attached_template_path(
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

pub(super) fn ensure_canonical_dotx_in_trusted_dir(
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
