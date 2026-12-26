//! Document lifecycle (`file.*`), Call 2 template trust, Call 4 lossy Save As, and viewport commands.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use rocx_contracts::{
    DocumentCoreProperties, DocumentCustomProperty, DocumentViewMode, DuplexMode, EditorMode,
    GridConfig, MarkupViewMode, PageSpreadMode, PrintColorMode, PrintCommentsMode,
    PrintPreviewGrid, SplitViewMode, TemplateTargetPolicy, UiScale, UiThemePreference,
    WordCountMethod, validate_custom_properties_list,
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
        "view.setWordCountMethod",
        false,
        false,
        can_always,
        exec_view_set_word_count_method,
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

mod open;
use self::open::{
    can_always, exec_export, exec_inspect_export_loss, exec_new_blank, exec_new_from_template,
    exec_open, exec_print_list_printers, exec_print_plan_job, exec_save, exec_save_as,
    exec_set_locale, resolve_trusted_attached_template_path,
};

mod view;
use self::view::{
    apply_attached_template_opt, can_toggle_baseline_grid, can_toggle_boundaries,
    can_toggle_dark_canvas, can_toggle_full_screen, can_toggle_gridlines,
    can_toggle_hide_whitespace, can_toggle_snap_to_grid, can_toggle_split_side_by_side,
    can_toggle_split_view, can_view_print_preview, exec_view_chrome_mode, exec_view_direction,
    exec_view_print_preview, exec_view_set_editor_mode, exec_view_set_page_spread,
    exec_view_set_print_preview_grid, exec_view_set_split_ratio, exec_view_set_theme,
    exec_view_set_view_mode, exec_view_set_word_count_method, exec_view_set_zoom,
    exec_view_toggle_full_screen, exec_view_toggle_hide_whitespace,
    exec_view_toggle_split_side_by_side, exec_view_toggle_split_view, exec_view_zoom_fit_page,
    exec_view_zoom_fit_width, exec_view_zoom_in, exec_view_zoom_optimal, exec_view_zoom_out,
    inspect_attached_template_opt,
};

mod doc_properties;
#[cfg(test)]
use self::doc_properties::strip_verbatim_disk_prefix;
use self::doc_properties::{
    can_set_properties, can_toggle_language_tags, can_toggle_ribbon_collapsed,
    can_toggle_style_spotlight, exec_doc_set_default_tab_stop, exec_doc_set_properties,
    exec_view_set_grid_config, exec_view_set_ui_scale, exec_view_toggle_baseline_grid,
    exec_view_toggle_boundaries, exec_view_toggle_dark_canvas, exec_view_toggle_gridlines,
    exec_view_toggle_language_tags, exec_view_toggle_ribbon_collapsed,
    exec_view_toggle_snap_to_grid, exec_view_toggle_style_spotlight, infer_export_format,
    parse_export_format, parse_import_format, serialize_template_outcome,
    templates_config_from_map,
};
pub(crate) use self::doc_properties::{core_properties_to_json, write_document_bytes};

const PRINTER_CACHE_TTL: Duration = Duration::from_secs(5);
static PRINTER_DISCOVERY_CACHE: Mutex<Option<(Instant, Vec<PrinterCapabilityInfo>)>> =
    Mutex::new(None);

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

const VIEWPORT_FIT_PADDING_PT: f64 = 32.0;
const MIN_OPTIMAL_CONTENT_WIDTH_PT: f64 = 72.0;

#[cfg(test)]
mod tests;
