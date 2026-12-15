//! Offline Mail Merge commands (`mailMerge.*`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rocx_store::{
    LifecycleOp, MAX_MAIL_MERGE_ROWS, MAX_MAIL_MERGE_SOURCE_BYTES, MailMergeBatchOptions,
    MailMergeDataSourceKind, MailMergeDataType, MailMergeDataset, MailMergeDestination,
    MailMergeError, MailMergeFieldMapData, MailMergeMainDocType, MailMergeSettings,
    TransactionOptions, TreeDocOp, materialize_mail_merge_separate_docx,
    materialize_mail_merge_single_docx, read_mail_merge_settings,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::commands::{
    CanExecuteState, RegisteredCommand, check_selection_editable, enabled_state,
    ensure_selection_editable, localized_disabled, obj_or_empty, opt_bool, opt_str, opt_usize,
    register_cmd, req_str, u32_to_usize,
};
use crate::error::CommandError;
use crate::sandbox::{read_sandboxed_regular_file, write_atomic_bytes};
use crate::session::EditorSession;

/// Output mode for `mailMerge.execute`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MailMergeExecuteMode {
    /// Stitch all non-skipped records into one `.docx` with Next Page section breaks.
    #[default]
    SingleDocx,
    /// Emit one standalone `.docx` per non-skipped record.
    SeparateDocx,
    /// Export all non-skipped records to a single concatenated `.pdf`.
    SinglePdf,
    /// Emit one standalone `.pdf` per non-skipped record.
    SeparatePdf,
}

impl MailMergeExecuteMode {
    fn parse(raw: &str) -> Result<Self, CommandError> {
        match raw.trim() {
            "singleDocx" | "single-docx" => Ok(Self::SingleDocx),
            "separateDocx" | "separate-docx" => Ok(Self::SeparateDocx),
            "singlePdf" | "single-pdf" => Ok(Self::SinglePdf),
            "separatePdf" | "separate-pdf" => Ok(Self::SeparatePdf),
            other => Err(CommandError::BadRequest(format!(
                "unsupported mailMerge mode `{other}`"
            ))),
        }
    }

    const fn as_str(self) -> &'static str {
        match self {
            Self::SingleDocx => "singleDocx",
            Self::SeparateDocx => "separateDocx",
            Self::SinglePdf => "singlePdf",
            Self::SeparatePdf => "separatePdf",
        }
    }
}

pub(super) fn register(entries: &mut BTreeMap<&'static str, RegisteredCommand>) {
    register_cmd(
        entries,
        "mailMerge.getState",
        false,
        false,
        can_exec_always,
        exec_get_state,
    );
    register_cmd(
        entries,
        "mailMerge.setSettings",
        true,
        false,
        can_exec_editable,
        exec_set_settings,
    );
    register_cmd(
        entries,
        "mailMerge.loadDataSource",
        false,
        false,
        can_exec_always,
        exec_load_data_source,
    );
    register_cmd(
        entries,
        "mailMerge.setPreviewRecord",
        false,
        false,
        can_exec_always,
        exec_set_preview_record,
    );
    register_cmd(
        entries,
        "mailMerge.insertField",
        true,
        true,
        can_exec_insert_field,
        exec_insert_field,
    );
    register_cmd(
        entries,
        "mailMerge.execute",
        false,
        false,
        can_exec_execute,
        exec_execute,
    );
}

fn can_exec_always(_session: &EditorSession) -> CanExecuteState {
    enabled_state(false)
}

fn can_exec_editable(session: &EditorSession) -> CanExecuteState {
    if session.is_viewing_mode() {
        return localized_disabled(session, "disabledReason.viewing");
    }
    enabled_state(read_mail_merge_settings(session.package()).is_some())
}

fn can_exec_insert_field(session: &EditorSession) -> CanExecuteState {
    if let Some(reason) = check_selection_editable(session) {
        return localized_disabled(session, reason);
    }
    enabled_state(false)
}

fn can_exec_execute(session: &EditorSession) -> CanExecuteState {
    if session.mail_merge_state().dataset.is_none() {
        return localized_disabled(session, "disabledReason.unavailable");
    }
    enabled_state(false)
}

fn map_mail_merge_err(err: MailMergeError) -> CommandError {
    match err {
        MailMergeError::LimitExceeded(msg) => {
            CommandError::Io(rocx_io::IoError::LimitExceeded(msg))
        }
        MailMergeError::InvalidData(msg) => CommandError::BadRequest(msg),
        MailMergeError::Store(e) => CommandError::Io(rocx_io::IoError::Store(e)),
    }
}

fn build_state_json(session: &mut EditorSession) -> Value {
    let settings = read_mail_merge_settings(session.package());
    let preview_skipped = if session.mail_merge_state().preview_cache.is_some() {
        session
            .ensure_layout()
            .map(|l| l.mail_merge_skipped)
            .unwrap_or(false)
    } else {
        false
    };
    let st = session.mail_merge_state();
    let (has_dataset, row_count, columns, preview_rows) = match &st.dataset {
        Some(ds) => {
            let preview_idx = st.preview_record;
            let active_row = preview_idx.and_then(|idx| ds.row_map(idx));
            let sample = ds.rows.iter().take(20).cloned().collect::<Vec<_>>();
            (
                true,
                ds.rows.len(),
                ds.headers.clone(),
                json!({
                    "activeRow": active_row,
                    "sampleRows": sample,
                }),
            )
        }
        None => (false, 0, Vec::new(), Value::Null),
    };
    json!({
        "settings": settings,
        "hasDataset": has_dataset,
        "sourceKind": st.source_kind,
        "sourcePath": st.source_path,
        "rowCount": row_count,
        "columns": columns,
        "previewRecordIndex": st.preview_record,
        "previewSkipped": preview_skipped,
        "preview": preview_rows,
    })
}

fn exec_get_state(
    session: &mut EditorSession,
    _params: &Value,
) -> Result<(bool, Value), CommandError> {
    Ok((false, build_state_json(session)))
}

fn exec_set_settings(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let clear = opt_bool(map, "clear")?.unwrap_or(false);
    let next_settings = if clear || map.get("settings").is_some_and(Value::is_null) {
        None
    } else if let Some(val) = map.get("settings") {
        let parsed: MailMergeSettings = serde_json::from_value(val.clone())
            .map_err(|err| CommandError::BadRequest(format!("invalid mailMerge settings: {err}")))?;
        Some(Box::new(parsed))
    } else {
        let mut cur = read_mail_merge_settings(session.package()).unwrap_or_default();
        if let Some(dt) = opt_str(map, "mainDocumentType")? {
            cur.main_document_type = MailMergeMainDocType::from_wml(dt);
        }
        if let Some(d_type) = opt_str(map, "dataType")? {
            cur.data_type = MailMergeDataType::from_wml(d_type);
        }
        if let Some(dest) = opt_str(map, "destination")? {
            cur.destination = Some(MailMergeDestination::from_wml(dest));
        }
        if let Some(q) = opt_str(map, "query")? {
            cur.query = (!q.is_empty()).then(|| q.to_owned());
        }
        if let Some(sup) = opt_bool(map, "doNotSuppressBlankLines")? {
            cur.do_not_suppress_blank_lines = sup;
        }
        if let Some(view) = opt_bool(map, "viewMergedData")? {
            cur.view_merged_data = view;
        }
        if let Some(fm_val) = map.get("fieldMapData") {
            let maps: Vec<MailMergeFieldMapData> = serde_json::from_value(fm_val.clone())
                .map_err(|err| CommandError::BadRequest(format!("invalid fieldMapData: {err}")))?;
            cur.set_field_maps(maps);
        }
        Some(Box::new(cur))
    };

    let chg = session.apply_lifecycle_op(
        &LifecycleOp::SetMailMergeSettings(next_settings),
        TransactionOptions::interactive(),
    )?;
    let changed = chg.from_revision != chg.to_revision;
    Ok((changed, build_state_json(session)))
}

fn parse_csv_delimiter_opt(raw: Option<&str>) -> Result<Option<char>, CommandError> {
    let Some(s) = raw else {
        return Ok(None);
    };
    match s {
        "," | "comma" => Ok(Some(',')),
        ";" | "semicolon" => Ok(Some(';')),
        "\t" | "\\t" | "tab" => Ok(Some('\t')),
        other => Err(CommandError::BadRequest(format!(
            "unsupported CSV delimiter `{other}`"
        ))),
    }
}

fn exec_load_data_source(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    if opt_bool(map, "clear")?.unwrap_or(false) {
        session.clear_mail_merge_dataset();
        return Ok((false, build_state_json(session)));
    }
    let limits = *session.resource_limits();
    let delim = parse_csv_delimiter_opt(opt_str(map, "delimiter")?)?;

    if let Some(raw_path) = opt_str(map, "path")? {
        let byte_cap = limits.max_part_bytes.min(MAX_MAIL_MERGE_SOURCE_BYTES);
        let (resolved, bytes) =
            read_sandboxed_regular_file(session.sandbox(), Path::new(raw_path), byte_cap)?;
        let ext = resolved
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let format = opt_str(map, "format")?.map(str::to_ascii_lowercase);
        let dataset = match format.as_deref().unwrap_or(ext.as_str()) {
            "json" => MailMergeDataset::parse_json(&bytes, &limits),
            "csv" | "tsv" | "txt" | "" => MailMergeDataset::parse_csv(&bytes, delim, &limits),
            other => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported mailMerge dataset format `{other}`"
                )));
            }
        }
        .map_err(map_mail_merge_err)?;
        session.set_mail_merge_dataset(dataset, Some(resolved.to_string_lossy().into_owned()));
        return Ok((false, build_state_json(session)));
    }

    if let Some(table_val) = map.get("table") {
        let table_obj = table_val.as_object().ok_or_else(|| {
            CommandError::BadRequest("`table` parameter must be an object".to_owned())
        })?;
        let headers: Vec<String> = serde_json::from_value(
            table_obj
                .get("headers")
                .cloned()
                .ok_or_else(|| CommandError::BadRequest("missing `table.headers`".to_owned()))?,
        )
        .map_err(|err| CommandError::BadRequest(format!("invalid `table.headers`: {err}")))?;
        let rows: Vec<Vec<String>> = serde_json::from_value(
            table_obj
                .get("rows")
                .cloned()
                .unwrap_or_else(|| Value::Array(Vec::new())),
        )
        .map_err(|err| CommandError::BadRequest(format!("invalid `table.rows`: {err}")))?;
        let dataset = MailMergeDataset::from_records(
            headers,
            rows,
            MailMergeDataSourceKind::InMemory,
            &limits,
        )
        .map_err(map_mail_merge_err)?;
        session.set_mail_merge_dataset(dataset, None);
        return Ok((false, build_state_json(session)));
    }

    if let Some(inline_val) = map.get("inline") {
        let obj = inline_val.as_object().ok_or_else(|| {
            CommandError::BadRequest("`inline` parameter must be an object".to_owned())
        })?;
        let fmt = obj
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("csv")
            .to_ascii_lowercase();
        let content = obj
            .get("content")
            .and_then(Value::as_str)
            .ok_or_else(|| CommandError::BadRequest("missing `inline.content`".to_owned()))?;
        let dataset = match fmt.as_str() {
            "json" => MailMergeDataset::parse_json(content.as_bytes(), &limits),
            "csv" | "tsv" => MailMergeDataset::parse_csv(content.as_bytes(), delim, &limits),
            other => {
                return Err(CommandError::BadRequest(format!(
                    "unsupported inline mailMerge format `{other}`"
                )));
            }
        }
        .map_err(map_mail_merge_err)?;
        session.set_mail_merge_dataset(dataset, None);
        return Ok((false, build_state_json(session)));
    }

    Err(CommandError::BadRequest(
        "mailMerge.loadDataSource requires `path`, `inline`, `table`, or `clear: true`".to_owned(),
    ))
}

fn exec_set_preview_record(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let record_index = if map.get("recordIndex").is_some_and(Value::is_null) {
        None
    } else if let Some(idx) = opt_usize(map, "recordIndex")? {
        Some(idx)
    } else if let Some(num) = opt_usize(map, "recordNumber")? {
        if num == 0 {
            return Err(CommandError::BadRequest(
                "1-based `recordNumber` must be >= 1".to_owned(),
            ));
        }
        Some(num - 1)
    } else {
        None
    };
    session.set_mail_merge_preview_record(record_index)?;
    Ok((false, build_state_json(session)))
}

fn exec_insert_field(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    ensure_selection_editable(session)?;
    let map = obj_or_empty(params)?;
    let kind = req_str(map, "kind")?.trim();
    let (instruction, placeholder) = build_mail_merge_instruction(kind, map)?;

    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let op = TreeDocOp::InsertComplexField {
        paragraph_id: ordered.start.paragraph_id,
        offset: u32_to_usize(ordered.start.utf16_offset),
        instruction: instruction.clone(),
        result: Some(placeholder),
    };
    let chg = session.transact_story(story, [op], TransactionOptions::interactive())?;
    Ok((
        chg.from_revision != chg.to_revision,
        json!({ "instruction": instruction }),
    ))
}

fn build_mail_merge_instruction(
    kind: &str,
    map: &serde_json::Map<String, Value>,
) -> Result<(String, String), CommandError> {
    match kind.to_ascii_uppercase().as_str() {
        "MERGEFIELD" => {
            let field_name = req_str(map, "fieldName")?.trim();
            if field_name.is_empty() {
                return Err(CommandError::BadRequest(
                    "`fieldName` must not be empty".to_owned(),
                ));
            }
            let quoted_name = quote_field_arg(field_name);
            let mut instr = format!("MERGEFIELD {quoted_name}");
            if let Some(before) = opt_str(map, "before")?
                && !before.is_empty()
            {
                instr.push_str(&format!(" \\b {}", quote_field_arg(before)));
            }
            if let Some(after) = opt_str(map, "after")?
                && !after.is_empty()
            {
                instr.push_str(&format!(" \\f {}", quote_field_arg(after)));
            }
            if opt_bool(map, "mapped")?.unwrap_or(false) {
                instr.push_str(" \\m");
            }
            if opt_bool(map, "vertical")?.unwrap_or(false) {
                instr.push_str(" \\v");
            }
            Ok((instr, format!("\u{00AB}{field_name}\u{00BB}")))
        }
        "ADDRESSBLOCK" => Ok(("ADDRESSBLOCK".to_owned(), "\u{00AB}AddressBlock\u{00BB}".to_owned())),
        "GREETINGLINE" => {
            let mut instr = "GREETINGLINE".to_owned();
            if let Some(fb) = opt_str(map, "fallback")?
                && !fb.is_empty()
            {
                instr.push_str(&format!(" \\e {}", quote_field_arg(fb)));
            }
            Ok((instr, "\u{00AB}GreetingLine\u{00BB}".to_owned()))
        }
        "NEXT" => Ok(("NEXT".to_owned(), String::new())),
        "MERGEREC" => Ok(("MERGEREC".to_owned(), "1".to_owned())),
        "MERGESEQ" => Ok(("MERGESEQ".to_owned(), "1".to_owned())),
        "NEXTIF" | "SKIPIF" => {
            let expr1 = req_str(map, "expr1")?;
            let op = req_str(map, "op")?;
            let expr2 = req_str(map, "expr2")?;
            let kw = kind.to_ascii_uppercase();
            Ok((
                format!(
                    "{kw} {} {op} {}",
                    quote_field_arg(expr1),
                    quote_field_arg(expr2)
                ),
                String::new(),
            ))
        }
        other => Err(CommandError::BadRequest(format!(
            "unsupported mail merge field kind `{other}`"
        ))),
    }
}

fn quote_field_arg(raw: &str) -> String {
    let escaped = raw.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}

fn exec_execute(
    session: &mut EditorSession,
    params: &Value,
) -> Result<(bool, Value), CommandError> {
    let map = obj_or_empty(params)?;
    let mode = MailMergeExecuteMode::parse(req_str(map, "mode")?)?;
    let out_raw = req_str(map, "outputPath")?;
    let max_records = opt_usize(map, "limit")?.map(|n| n.min(MAX_MAIL_MERGE_ROWS));
    let prefix = opt_str(map, "prefix")?;

    let dataset = session
        .mail_merge_state()
        .dataset
        .as_ref()
        .cloned()
        .ok_or_else(|| {
            CommandError::BadRequest("no mail merge dataset is currently loaded".to_owned())
        })?;
    let batch_opts = MailMergeBatchOptions { max_records };

    match mode {
        MailMergeExecuteMode::SingleDocx => {
            let target = session.sandbox().resolve_write_path(Path::new(out_raw))?;
            let res = materialize_mail_merge_single_docx(session.package(), &dataset, &batch_opts)
                .map_err(map_mail_merge_err)?;
            ensure_parent_dir(&target)?;
            write_atomic_bytes(session.sandbox(), &target, &res.docx_bytes)?;
            Ok((
                false,
                json!({
                    "mode": mode.as_str(),
                    "totalRecords": res.total_records,
                    "mergedRecords": res.merged_records,
                    "skippedRecords": res.skipped_records,
                    "outputPaths": [target.to_string_lossy()],
                }),
            ))
        }
        MailMergeExecuteMode::SinglePdf => {
            let target = session.sandbox().resolve_write_path(Path::new(out_raw))?;
            let res = materialize_mail_merge_single_docx(session.package(), &dataset, &batch_opts)
                .map_err(map_mail_merge_err)?;
            let pdf_bytes = session.export_package_to_pdf_bytes(&res.package)?;
            ensure_parent_dir(&target)?;
            write_atomic_bytes(session.sandbox(), &target, &pdf_bytes)?;
            Ok((
                false,
                json!({
                    "mode": mode.as_str(),
                    "totalRecords": res.total_records,
                    "mergedRecords": res.merged_records,
                    "skippedRecords": res.skipped_records,
                    "outputPaths": [target.to_string_lossy()],
                }),
            ))
        }
        MailMergeExecuteMode::SeparateDocx => {
            let (dir, stem) = resolve_separate_output_dir_and_stem(Path::new(out_raw), prefix);
            let _ = session
                .sandbox()
                .resolve_write_path(&dir.join(format!("{stem}_0001.docx")))?;
            let res =
                materialize_mail_merge_separate_docx(session.package(), &dataset, &batch_opts)
                    .map_err(map_mail_merge_err)?;
            let mut paths = Vec::with_capacity(res.records.len());
            for rec in &res.records {
                let candidate = dir.join(format!("{stem}_{:04}.docx", rec.merge_seq));
                let target = session.sandbox().resolve_write_path(&candidate)?;
                ensure_parent_dir(&target)?;
                write_atomic_bytes(session.sandbox(), &target, &rec.docx_bytes)?;
                paths.push(target.to_string_lossy().into_owned());
            }
            Ok((
                false,
                json!({
                    "mode": mode.as_str(),
                    "totalRecords": res.total_records,
                    "mergedRecords": res.merged_records,
                    "skippedRecords": res.skipped_records,
                    "outputPaths": paths,
                }),
            ))
        }
        MailMergeExecuteMode::SeparatePdf => {
            let (dir, stem) = resolve_separate_output_dir_and_stem(Path::new(out_raw), prefix);
            let _ = session
                .sandbox()
                .resolve_write_path(&dir.join(format!("{stem}_0001.pdf")))?;
            let res =
                materialize_mail_merge_separate_docx(session.package(), &dataset, &batch_opts)
                    .map_err(map_mail_merge_err)?;
            let mut paths = Vec::with_capacity(res.packages.len());
            for (_rec_num, merge_seq, pkg) in &res.packages {
                let candidate = dir.join(format!("{stem}_{merge_seq:04}.pdf"));
                let target = session.sandbox().resolve_write_path(&candidate)?;
                let pdf_bytes = session.export_package_to_pdf_bytes(pkg)?;
                ensure_parent_dir(&target)?;
                write_atomic_bytes(session.sandbox(), &target, &pdf_bytes)?;
                paths.push(target.to_string_lossy().into_owned());
            }
            Ok((
                false,
                json!({
                    "mode": mode.as_str(),
                    "totalRecords": res.total_records,
                    "mergedRecords": res.merged_records,
                    "skippedRecords": res.skipped_records,
                    "outputPaths": paths,
                }),
            ))
        }
    }
}

fn ensure_parent_dir(path: &Path) -> Result<(), CommandError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
        && !parent.exists()
    {
        std::fs::create_dir_all(parent).map_err(|err| {
            CommandError::Io(rocx_io::IoError::InvalidInput(format!(
                "unable to create output directory `{}`: {err}",
                parent.display()
            )))
        })?;
    }
    Ok(())
}

fn resolve_separate_output_dir_and_stem(out_path: &Path, prefix: Option<&str>) -> (PathBuf, String) {
    let ext = out_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if matches!(ext.as_str(), "docx" | "pdf") {
        let dir = out_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
        let stem = prefix
            .filter(|p| !p.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| {
                out_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "merged".to_owned());
        (dir, sanitize_file_stem(&stem))
    } else {
        let stem = prefix
            .filter(|p| !p.trim().is_empty())
            .unwrap_or("merged");
        (out_path.to_path_buf(), sanitize_file_stem(stem))
    }
}

fn sanitize_file_stem(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.trim_matches('_').is_empty() {
        "merged".to_owned()
    } else {
        cleaned
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_contracts::{CommandId, ResourceLimits};
    use rocx_store::{OoxmlPackage, validate_package_invariants};
    use serde_json::json;

    use crate::commands::CommandRequest;
    use crate::sandbox::PathSandbox;
    use crate::session::{EditorSession, SessionConfig};

    static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);
    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            let n = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rocx_mm_cmd_{tag}_{}_{}",
                std::process::id(),
                n
            ));
            std::fs::create_dir_all(&dir).unwrap();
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

    #[test]
    fn mail_merge_commands_load_preview_insert_and_execute_single_separate_and_pdf() {
        let dir = TempDirGuard::new("main");
        let outside = TempDirGuard::new("outside");
        let csv_path = dir.path().join("contacts.csv");
        std::fs::write(
            &csv_path,
            "First Name,Last Name,Status\nAda,Lovelace,Active\nSkip,User,Inactive\nGrace,Hopper,Active\n",
        )
        .unwrap();

        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(
                vec![dir.path().to_path_buf()],
                vec![dir.path().to_path_buf()],
            ),
            ..SessionConfig::default()
        })
        .unwrap();

        // Insert GREETINGLINE and MERGEFIELD
        session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.insertField").unwrap(),
                json!({ "kind": "GREETINGLINE", "fallback": "Dear Guest," }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.insertField").unwrap(),
                json!({ "kind": "MERGEFIELD", "fieldName": "First Name", "before": " - " }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.setSettings").unwrap(),
                json!({ "mainDocumentType": "formLetters", "dataType": "textFile" }),
            ))
            .unwrap();

        // PathSandbox rejects outside read path
        let outside_csv = outside.path().join("secret.csv");
        std::fs::write(&outside_csv, "A\n1\n").unwrap();
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.loadDataSource").unwrap(),
                json!({ "path": outside_csv.to_string_lossy() }),
            ))
            .unwrap_err();
        assert!(matches!(err, crate::error::CommandError::SandboxViolation(_)));

        // Load sandboxed CSV
        let loaded = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.loadDataSource").unwrap(),
                json!({ "path": csv_path.to_string_lossy() }),
            ))
            .unwrap();
        assert_eq!(loaded.data["rowCount"], 3);
        assert_eq!(loaded.data["previewRecordIndex"], 0);

        // Preview record switching
        let p2 = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.setPreviewRecord").unwrap(),
                json!({ "recordIndex": 2 }),
            ))
            .unwrap();
        assert_eq!(p2.data["previewRecordIndex"], 2);
        assert_eq!(p2.data["preview"]["activeRow"]["First Name"], "Grace");

        // Execute singleDocx + singlePdf + separateDocx + separatePdf with limit=2
        let single_docx = dir.path().join("merged.docx");
        let r_single = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.execute").unwrap(),
                json!({ "mode": "singleDocx", "outputPath": single_docx.to_string_lossy() }),
            ))
            .unwrap();
        assert_eq!(r_single.data["mergedRecords"], 3);
        let bytes = std::fs::read(&single_docx).unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        validate_package_invariants(&pkg).unwrap();

        let single_pdf = dir.path().join("merged.pdf");
        let r_pdf = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.execute").unwrap(),
                json!({ "mode": "singlePdf", "outputPath": single_pdf.to_string_lossy(), "limit": 2 }),
            ))
            .unwrap();
        assert_eq!(r_pdf.data["mergedRecords"], 2);
        let pdf_bytes = std::fs::read(&single_pdf).unwrap();
        assert!(pdf_bytes.starts_with(b"%PDF-"));

        let sep_dir = dir.path().join("out_sep");
        std::fs::create_dir_all(&sep_dir).unwrap();
        let r_sep = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.execute").unwrap(),
                json!({ "mode": "separateDocx", "outputPath": sep_dir.to_string_lossy(), "limit": 2 }),
            ))
            .unwrap();
        assert_eq!(r_sep.data["mergedRecords"], 2);
        assert!(sep_dir.join("merged_0001.docx").exists());
        assert!(sep_dir.join("merged_0002.docx").exists());
    }

    #[test]
    fn mail_merge_insert_field_enforces_protection_and_locked_sdt() {
        use rocx_store::{
            ContentControlKind, ContentControlLock, DocumentProtectionEdit, LifecycleOp,
            StoreRejection, TransactionOptions, TreeDocOp,
        };

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        // 1. Forms protection rejects mailMerge.insertField with DocumentProtected.
        session
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::Forms,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        let err = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.insertField").unwrap(),
                json!({ "kind": "MERGEFIELD", "fieldName": "FirstName" }),
            ))
            .unwrap_err();
        assert!(matches!(
            err,
            crate::error::CommandError::Rejected(StoreRejection::DocumentProtected)
        ));

        // Turn protection off, insert contentLocked block SDT, move caret into it, verify ContentControlLocked.
        session
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::None,
                    enforced: false,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .unwrap();
        let para = session.ordered_selection().start.paragraph_id;
        let story = session.selection().story().clone();
        session
            .transact_story(
                story,
                [TreeDocOp::InsertContentControl {
                    anchor_id: para,
                    range: None,
                    kind: ContentControlKind::PlainText,
                    alias: None,
                    tag: Some("locked".to_owned()),
                    lock: Some(ContentControlLock::SdtContentLocked),
                    insert_after: true,
                    placeholder: Some("locked text".to_owned()),
                    tab_index: None,
                    required: false,
                    validation: None,
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("nav.goTo").unwrap(),
                json!({ "kind": "paragraph", "value": "2" }),
            ))
            .unwrap();
        let err_sdt = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.insertField").unwrap(),
                json!({ "kind": "MERGEFIELD", "fieldName": "FirstName" }),
            ))
            .unwrap_err();
        assert!(matches!(
            err_sdt,
            crate::error::CommandError::Rejected(StoreRejection::ContentControlLocked)
        ));
    }

    #[test]
    fn mail_merge_load_data_source_rejects_symlinks_and_directories() {
        let dir = TempDirGuard::new("symlink_src");
        let sub_dir = dir.path().join("subdir.csv");
        std::fs::create_dir_all(&sub_dir).unwrap();
        let real_csv = dir.path().join("real.csv");
        std::fs::write(&real_csv, "Name\nAda\n").unwrap();
        let link_csv = dir.path().join("link.csv");

        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(
                vec![dir.path().to_path_buf()],
                vec![dir.path().to_path_buf()],
            ),
            ..SessionConfig::default()
        })
        .unwrap();

        // Non-regular file (directory named .csv) must be rejected cleanly.
        let dir_err = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.loadDataSource").unwrap(),
                json!({ "path": sub_dir.to_string_lossy() }),
            ))
            .unwrap_err();
        assert!(matches!(
            dir_err,
            crate::error::CommandError::SandboxViolation(_) | crate::error::CommandError::Io(_)
        ));

        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&real_csv, &link_csv).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&real_csv, &link_csv).is_ok();
        if linked {
            let link_err = session
                .execute_command(CommandRequest::new(
                    CommandId::new("mailMerge.loadDataSource").unwrap(),
                    json!({ "path": link_csv.to_string_lossy() }),
                ))
                .unwrap_err();
            assert!(matches!(link_err, crate::error::CommandError::SandboxViolation(_)));
        }
    }

    #[test]
    fn mail_merge_state_resets_when_document_replaced() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.loadDataSource").unwrap(),
                json!({
                    "table": {
                        "headers": ["Name"],
                        "rows": [["Ada"], ["Grace"]]
                    }
                }),
            ))
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.setPreviewRecord").unwrap(),
                json!({ "recordIndex": 1 }),
            ))
            .unwrap();
        let before = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.getState").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert_eq!(before.data["hasDataset"], true);
        assert_eq!(before.data["rowCount"], 2);
        assert_eq!(before.data["previewRecordIndex"], 1);

        session
            .execute_command(CommandRequest::new(
                CommandId::new("file.newBlank").unwrap(),
                json!({}),
            ))
            .unwrap();
        let after = session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.getState").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert_eq!(after.data["hasDataset"], false);
        assert_eq!(after.data["rowCount"], 0);
        assert!(after.data["previewRecordIndex"].is_null());
        assert!(after.data["sourcePath"].is_null());
        assert!(after.data["columns"].as_array().unwrap().is_empty());
    }

    #[test]
    fn mail_merge_separate_outputs_enforce_sandbox_even_with_zero_emitted_records() {
        let dir = TempDirGuard::new("sep_sandbox_in");
        let outside = TempDirGuard::new("sep_sandbox_out");
        let mut session = EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(
                vec![dir.path().to_path_buf()],
                vec![dir.path().to_path_buf()],
            ),
            ..SessionConfig::default()
        })
        .unwrap();

        // SKIPIF 1 = 1 skips every record => 0 emitted records.
        let para = session.ordered_selection().start.paragraph_id;
        let story = session.selection().story().clone();
        session
            .transact_story(
                story,
                [rocx_store::TreeDocOp::InsertComplexField {
                    paragraph_id: para,
                    offset: 0,
                    instruction: "SKIPIF 1 = 1".to_owned(),
                    result: None,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .unwrap();
        session
            .execute_command(CommandRequest::new(
                CommandId::new("mailMerge.loadDataSource").unwrap(),
                json!({
                    "table": {
                        "headers": ["Name"],
                        "rows": [["Ada"]]
                    }
                }),
            ))
            .unwrap();

        for mode in ["separateDocx", "separatePdf"] {
            let err = session
                .execute_command(CommandRequest::new(
                    CommandId::new("mailMerge.execute").unwrap(),
                    json!({
                        "mode": mode,
                        "outputPath": outside.path().to_string_lossy(),
                    }),
                ))
                .unwrap_err();
            assert!(
                matches!(err, crate::error::CommandError::SandboxViolation(_)),
                "mode={mode} must reject out-of-sandbox outputPath even when 0 records emit: {err:?}"
            );
        }
    }
}
