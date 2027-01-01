use super::*;

pub(super) fn map_optional_clipboard_error(err: arboard::Error) -> Result<(), NativeIoError> {
    match err {
        arboard::Error::ClipboardNotSupported | arboard::Error::ClipboardOccupied => {
            Err(NativeIoError::ClipboardUnavailable(err.to_string()))
        }
        arboard::Error::ContentNotAvailable
        | arboard::Error::ConversionFailure
        | arboard::Error::Unknown { .. } => Ok(()),
        other => Err(NativeIoError::ClipboardUnavailable(other.to_string())),
    }
}

pub(super) fn read_bounded_clipboard_text(
    clip: &mut arboard::Clipboard,
) -> Result<Option<String>, NativeIoError> {
    let raw = match clip.get().text() {
        Ok(text) => text,
        Err(err) => {
            map_optional_clipboard_error(err)?;
            return Ok(None);
        }
    };
    normalize_bounded_clipboard_text(raw)
}

pub(super) fn normalize_bounded_clipboard_text(
    raw: String,
) -> Result<Option<String>, NativeIoError> {
    if raw.len() > MAX_CLIPBOARD_BYTES {
        return Err(NativeIoError::PayloadTooLarge(format!(
            "OS clipboard text exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    if normalized.is_empty() {
        Ok(None)
    } else {
        Ok(Some(normalized))
    }
}

pub(super) fn read_bounded_clipboard_html(
    clip: &mut arboard::Clipboard,
) -> Result<Option<String>, NativeIoError> {
    let raw = match clip.get().html() {
        Ok(html) => html,
        Err(err) => {
            map_optional_clipboard_error(err)?;
            return Ok(None);
        }
    };
    if raw.len() > MAX_CLIPBOARD_BYTES {
        return Err(NativeIoError::PayloadTooLarge(format!(
            "OS clipboard HTML exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    let cleaned = strip_cf_html_header(&raw);
    if cleaned.trim().is_empty() {
        Ok(None)
    } else {
        Ok(Some(cleaned))
    }
}

pub(super) fn read_bounded_clipboard_image(
    clip: &mut arboard::Clipboard,
) -> Result<Option<Vec<u8>>, NativeIoError> {
    let img = match clip.get().image() {
        Ok(img) => img,
        Err(err) => {
            map_optional_clipboard_error(err)?;
            return Ok(None);
        }
    };
    let png = rgba_image_to_png(img.width, img.height, &img.bytes)?;
    Ok(Some(png))
}

pub(super) fn validate_clipboard_payload_bounds(
    payload: &ClipboardPayload,
) -> Result<(), NativeIoError> {
    if let Some(text) = payload.plain_text.as_deref()
        && text.len() > MAX_CLIPBOARD_BYTES
    {
        return Err(NativeIoError::PayloadTooLarge(format!(
            "clipboard plain text exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    if let Some(html) = payload.word_html.as_deref()
        && html.len() > MAX_CLIPBOARD_BYTES
    {
        return Err(NativeIoError::PayloadTooLarge(format!(
            "clipboard HTML exceeds {MAX_CLIPBOARD_BYTES} bytes"
        )));
    }
    if let Some(png) = payload.png_bytes.as_deref()
        && png.len() > MAX_CLIPBOARD_IMAGE_BYTES
    {
        return Err(NativeIoError::PayloadTooLarge(format!(
            "clipboard PNG exceeds {MAX_CLIPBOARD_IMAGE_BYTES} bytes"
        )));
    }
    Ok(())
}

/// Validates RGBA8 dimensions and encodes raw pixels into bounded PNG bytes.
pub fn rgba_image_to_png(
    width: usize,
    height: usize,
    rgba: &[u8],
) -> Result<Vec<u8>, NativeIoError> {
    let max_dim = MAX_IMAGE_DIMENSION_PX as usize;
    if width == 0 || height == 0 || width > max_dim || height > max_dim {
        return Err(NativeIoError::InvalidImage(format!(
            "clipboard image dimensions {width}x{height} exceed 1..={MAX_IMAGE_DIMENSION_PX}"
        )));
    }
    let expected = width
        .checked_mul(height)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| NativeIoError::InvalidImage("image byte size overflow".to_owned()))?;
    if u64::try_from(expected).unwrap_or(u64::MAX) > MAX_IMAGE_ALLOC_BYTES {
        return Err(NativeIoError::PayloadTooLarge(format!(
            "decoded RGBA image {expected} bytes exceeds {MAX_IMAGE_ALLOC_BYTES}"
        )));
    }
    if rgba.len() != expected {
        return Err(NativeIoError::InvalidImage(format!(
            "expected {expected} RGBA bytes for {width}x{height}, got {}",
            rgba.len()
        )));
    }
    let w_u32 = u32::try_from(width)
        .map_err(|_| NativeIoError::InvalidImage("image width overflow".to_owned()))?;
    let h_u32 = u32::try_from(height)
        .map_err(|_| NativeIoError::InvalidImage("image height overflow".to_owned()))?;

    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(rgba, w_u32, h_u32, ExtendedColorType::Rgba8)
        .map_err(|err| NativeIoError::InvalidImage(format!("PNG encode failed: {err}")))?;
    if out.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(NativeIoError::PayloadTooLarge(format!(
            "encoded PNG {} bytes exceeds {MAX_CLIPBOARD_IMAGE_BYTES}",
            out.len()
        )));
    }
    Ok(out)
}

/// Decodes bounded PNG bytes into `(width, height, rgba8_bytes)` checking header bounds first.
pub fn png_to_rgba_image(png_bytes: &[u8]) -> Result<(usize, usize, Vec<u8>), NativeIoError> {
    if png_bytes.is_empty() || png_bytes.len() > MAX_CLIPBOARD_IMAGE_BYTES {
        return Err(NativeIoError::PayloadTooLarge(format!(
            "clipboard PNG length {} outside 1..={MAX_CLIPBOARD_IMAGE_BYTES}",
            png_bytes.len()
        )));
    }
    let reader = ImageReader::with_format(Cursor::new(png_bytes), ImageFormat::Png);
    let (w_u32, h_u32) = reader
        .into_dimensions()
        .map_err(|err| NativeIoError::InvalidImage(format!("invalid PNG header: {err}")))?;
    let width = w_u32 as usize;
    let height = h_u32 as usize;
    let max_dim = MAX_IMAGE_DIMENSION_PX as usize;
    if width == 0 || height == 0 || width > max_dim || height > max_dim {
        return Err(NativeIoError::InvalidImage(format!(
            "PNG dimensions {width}x{height} exceed 1..={MAX_IMAGE_DIMENSION_PX}"
        )));
    }
    let alloc_bytes = width
        .checked_mul(height)
        .and_then(|px| px.checked_mul(4))
        .ok_or_else(|| NativeIoError::InvalidImage("PNG pixel buffer overflow".to_owned()))?;
    if u64::try_from(alloc_bytes).unwrap_or(u64::MAX) > MAX_IMAGE_ALLOC_BYTES {
        return Err(NativeIoError::PayloadTooLarge(format!(
            "PNG RGBA buffer {alloc_bytes} bytes exceeds {MAX_IMAGE_ALLOC_BYTES}"
        )));
    }
    let rgba = ImageReader::with_format(Cursor::new(png_bytes), ImageFormat::Png)
        .decode()
        .map_err(|err| NativeIoError::InvalidImage(format!("PNG decode failed: {err}")))?
        .into_rgba8()
        .into_raw();
    Ok((width, height, rgba))
}

/// Extracts inner fragment from `<!--StartFragment-->...<!--EndFragment-->` so `arboard` avoids
/// nesting duplicate CF_HTML wrappers on Windows/macOS.
#[must_use]
pub fn extract_html_fragment(html: &str) -> &str {
    if let Some(start_idx) = html.find(START_FRAGMENT_MARKER) {
        let after_start = &html[start_idx + START_FRAGMENT_MARKER.len()..];
        if let Some(end_idx) = after_start.find(END_FRAGMENT_MARKER) {
            return after_start[..end_idx].trim();
        }
        return after_start.trim();
    }
    html.trim()
}

pub(super) fn strip_cf_html_header(raw: &str) -> String {
    if let Some(lt_idx) = raw.find('<') {
        let prefix = &raw[..lt_idx];
        if prefix.contains("Version:") || prefix.contains("StartHTML:") {
            return raw[lt_idx..].to_owned();
        }
    }
    raw.to_owned()
}

/// Executes `edit.copy` or `edit.cut` and synchronizes the generated payload to `backend`.
pub fn sync_copy_or_cut(
    session: &mut EditorSession,
    is_cut: bool,
    backend: &mut dyn OsClipboardBackend,
) -> Result<CommandOutcome, NativeIoError> {
    let cmd_str = if is_cut { "edit.cut" } else { "edit.copy" };
    let cmd_id = CommandId::new(cmd_str).map_err(|err| NativeIoError::Command(err.to_string()))?;
    let outcome = session
        .execute_command(CommandRequest::new(cmd_id, json!({})))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;

    push_session_clipboard_to_backend(session, backend)?;
    Ok(outcome)
}

/// Pushes `session.last_clipboard()` onto `backend` if present.
pub fn push_session_clipboard_to_backend(
    session: &EditorSession,
    backend: &mut dyn OsClipboardBackend,
) -> Result<(), NativeIoError> {
    if let Some(payload) = session.last_clipboard() {
        backend.write_payload(payload)?;
    }
    Ok(())
}

/// Reads `backend` and builds a bounded `edit.paste` request, preserving `session.last_clipboard()`
/// lossless `ooxmlFragment` when the OS clipboard still reflects the same copy.
pub fn prepare_paste_command(
    session: &EditorSession,
    mode: PasteMode,
    mut req: CommandRequest,
    backend: &mut dyn OsClipboardBackend,
) -> Result<CommandRequest, NativeIoError> {
    let has_explicit = req.params.as_object().is_some_and(|map| {
        [
            "plainText",
            "plain_text",
            "wordHtml",
            "word_html",
            "ooxmlFragment",
            "ooxml_fragment",
            "pngBytes",
            "png_bytes",
            "pngBase64",
        ]
        .iter()
        .any(|key| map.contains_key(*key))
    });
    if has_explicit {
        return Ok(req);
    }

    let os_payload = backend.read_payload()?;
    validate_clipboard_payload_bounds(&os_payload)?;

    if os_matches_session_clipboard(&os_payload, session.last_clipboard()) {
        return Ok(ensure_paste_mode(req, mode));
    }

    let Some(obj) = req.params.as_object_mut() else {
        return Ok(req);
    };
    inject_payload_fields(obj, &os_payload);
    Ok(ensure_paste_mode(req, mode))
}

/// Reads `backend` payload and executes `edit.paste` with `mode`.
pub fn paste_from_backend(
    session: &mut EditorSession,
    mode: PasteMode,
    backend: &mut dyn OsClipboardBackend,
) -> Result<CommandOutcome, NativeIoError> {
    let cmd_id =
        CommandId::new("edit.paste").map_err(|err| NativeIoError::Command(err.to_string()))?;
    let base_req = CommandRequest::new(cmd_id, json!({}));
    let req = prepare_paste_command(session, mode, base_req, backend)?;
    session
        .execute_command(req)
        .map_err(|err| NativeIoError::Command(err.to_string()))
}

pub(super) fn ensure_paste_mode(mut req: CommandRequest, mode: PasteMode) -> CommandRequest {
    let mode_str = match mode {
        PasteMode::KeepSourceFormatting => "keepSourceFormatting",
        PasteMode::MergeFormatting => "mergeFormatting",
        PasteMode::KeepTextOnly => "keepTextOnly",
    };
    if let Some(obj) = req.params.as_object_mut()
        && !obj.contains_key("mode")
    {
        obj.insert("mode".to_owned(), Value::String(mode_str.to_owned()));
    }
    req
}

pub(super) fn inject_payload_fields(obj: &mut Map<String, Value>, payload: &ClipboardPayload) {
    let mut inserted = false;
    if let Some(text) = payload.plain_text.as_deref()
        && !text.is_empty()
    {
        obj.insert("plainText".to_owned(), Value::String(text.to_owned()));
        inserted = true;
    }
    if let Some(html) = payload.word_html.as_deref()
        && !html.trim().is_empty()
    {
        obj.insert("wordHtml".to_owned(), Value::String(html.to_owned()));
        inserted = true;
    }
    if let Some(png) = payload.png_bytes.as_deref()
        && !png.is_empty()
    {
        obj.insert("pngBase64".to_owned(), Value::String(encode_base64(png)));
        inserted = true;
    }
    if !inserted {
        // Explicit empty payload prevents `edit.paste` from falling back to `session.last_clipboard()`.
        obj.insert("plainText".to_owned(), Value::String(String::new()));
    }
}

pub(super) fn os_matches_session_clipboard(
    os: &ClipboardPayload,
    session_last: Option<&ClipboardPayload>,
) -> bool {
    let Some(last) = session_last else {
        return false;
    };
    if os.plain_text.is_none() && os.word_html.is_none() && os.png_bytes.is_none() {
        return false;
    }
    if let Some(last_png) = last.png_bytes.as_deref() {
        return os
            .png_bytes
            .as_deref()
            .is_some_and(|os_png| png_contents_equal(os_png, last_png));
    }
    if os.png_bytes.is_some() {
        return false;
    }
    if os.plain_text != last.plain_text {
        return false;
    }
    match (
        normalized_html_opt(os.word_html.as_deref()),
        normalized_html_opt(last.word_html.as_deref()),
    ) {
        (Some(os_frag), Some(last_frag)) => os_frag == last_frag,
        (None, Some(_)) => true,
        (Some(_), None) => false,
        (None, None) => true,
    }
}

pub(super) fn png_contents_equal(lhs: &[u8], rhs: &[u8]) -> bool {
    if lhs == rhs {
        return true;
    }
    match (png_to_rgba_image(lhs), png_to_rgba_image(rhs)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

pub(super) fn normalized_html_opt(raw: Option<&str>) -> Option<&str> {
    raw.map(extract_html_fragment).filter(|s| !s.is_empty())
}

pub(super) fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3).saturating_mul(4));
    for chunk in bytes.chunks(3) {
        let b0 = usize::from(chunk[0]);
        let b1 = usize::from(chunk.get(1).copied().unwrap_or(0));
        let b2 = usize::from(chunk.get(2).copied().unwrap_or(0));
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(char::from(BASE64_TABLE[(triple >> 18) & 0x3F]));
        out.push(char::from(BASE64_TABLE[(triple >> 12) & 0x3F]));
        if chunk.len() > 1 {
            out.push(char::from(BASE64_TABLE[(triple >> 6) & 0x3F]));
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(char::from(BASE64_TABLE[triple & 0x3F]));
        } else {
            out.push('=');
        }
    }
    out
}

/// Returns native `rfd` extension filters for `kind`.
#[must_use]
pub fn file_filters_for_kind(kind: FileDialogKind) -> &'static [FileFilterSpec] {
    match kind {
        FileDialogKind::Open => OPEN_FILTERS,
        FileDialogKind::SaveAs => SAVE_AS_FILTERS,
        FileDialogKind::SaveAsMarkdown => SAVE_AS_MD_FILTERS,
        FileDialogKind::SaveAsOdt => SAVE_AS_ODT_FILTERS,
        FileDialogKind::SaveAsFodt => SAVE_AS_FODT_FILTERS,
        FileDialogKind::SaveAsHwpx => SAVE_AS_HWPX_FILTERS,
        FileDialogKind::SaveAsTemplate | FileDialogKind::NewFromTemplate => TEMPLATE_FILTERS,
        FileDialogKind::ExportMarkdown => EXPORT_MD_FILTERS,
        FileDialogKind::ExportOdt => EXPORT_ODT_FILTERS,
        FileDialogKind::ExportFodt => EXPORT_FODT_FILTERS,
        FileDialogKind::ExportHwpx => EXPORT_HWPX_FILTERS,
        FileDialogKind::ExportPdf | FileDialogKind::ExportRedactedPdf => EXPORT_PDF_FILTERS,
        FileDialogKind::ExportRtf => EXPORT_RTF_FILTERS,
        FileDialogKind::ExportTxt => EXPORT_TXT_FILTERS,
        FileDialogKind::ExportHtml => EXPORT_HTML_FILTERS,
        FileDialogKind::ExportEpub => EXPORT_EPUB_FILTERS,
        FileDialogKind::InsertImage
        | FileDialogKind::ReplaceImage
        | FileDialogKind::WatermarkImage => IMAGE_FILTERS,
        FileDialogKind::ImportStyles | FileDialogKind::MasterTemplate => IMPORT_STYLES_FILTERS,
        FileDialogKind::CompareDocx | FileDialogKind::MergeDocx => COMPARE_DOCX_FILTERS,
        FileDialogKind::Concordance => CONCORDANCE_FILTERS,
        FileDialogKind::MailMergeData => MAIL_MERGE_DATA_FILTERS,
        FileDialogKind::MasterSubDoc => COMPARE_DOCX_FILTERS,
        FileDialogKind::OleAttachment => OLE_FILTERS,
        FileDialogKind::EmbeddedMedia => MEDIA_FILTERS,
        FileDialogKind::MediaPoster => IMAGE_FILTERS,
        FileDialogKind::ExtractMedia => EXTRACT_MEDIA_FILTERS,
        FileDialogKind::InstallDictionary => DICTIONARY_FILTERS,
        FileDialogKind::InstallDictionaryDic => DICTIONARY_DIC_FILTERS,
        FileDialogKind::InstallCompliancePack | FileDialogKind::ExportCompliancePack => {
            COMPLIANCE_PACK_FILTERS
        }
        FileDialogKind::ImportEditionLicense => EDITION_LICENSE_FILTERS,
    }
}

/// Returns `true` when `path` ends with a Markdown file extension (`.md` or `.markdown`).
#[must_use]
pub fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

/// Returns `true` when `path` ends with an OpenDocument Text file extension (`.odt`).
#[must_use]
pub fn is_odt_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("odt"))
}

/// Returns `true` when `path` ends with a Flat OpenDocument Text file extension (`.fodt`).
#[must_use]
pub fn is_fodt_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("fodt"))
}

/// Returns `true` when `path` ends with a Hancom Hangul file extension (`.hwpx`).
#[must_use]
pub fn is_hwpx_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("hwpx"))
}

/// Computes a default `.docx` Save As target derived from `session`'s active document stem/folder.
#[must_use]
pub fn default_docx_save_target(session: &EditorSession) -> DefaultSaveTarget {
    let lifecycle = session.lifecycle();
    let dir = lifecycle
        .source_path
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    let stem = current_doc_stem(
        lifecycle.source_path.as_deref(),
        lifecycle.display_name.as_deref(),
    );
    DefaultSaveTarget {
        directory: dir,
        file_name: format!("{stem}.docx"),
        kind: FileDialogKind::SaveAs,
    }
}

/// Prepare the suggested folder only when opening the native template save dialog.
pub(crate) fn prepare_template_directory(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
    dir: &Path,
) -> bool {
    if sandbox.is_confined() {
        return sandbox.resolve_write_path(&dir.join("Normal.dotx")).is_ok()
            && sandbox.resolve_read_dir(dir).is_ok();
    }
    dir.parent() == Some(profile.templates_dir().as_path())
        && rocx_app_core::profile::ensure_dir_no_symlink(&profile.templates_dir()).is_ok()
        && rocx_app_core::profile::ensure_dir_no_symlink(dir).is_ok()
}

/// Computes suggested initial directory, filename, and dialog kind.
#[must_use]
pub fn default_save_target_for_session(
    session: &EditorSession,
    profile: &ProfilePaths,
    as_template: bool,
) -> DefaultSaveTarget {
    let lifecycle = session.lifecycle();
    if as_template {
        let stem = current_doc_stem(
            lifecycle.source_path.as_deref(),
            lifecycle.display_name.as_deref(),
        );
        return DefaultSaveTarget {
            directory: Some(profile.locale_templates_dir(
                &rocx_layout::resolve_document_main_language(session.package()),
            )),
            file_name: format!("{stem}.dotx"),
            kind: FileDialogKind::SaveAsTemplate,
        };
    }

    let dir = lifecycle
        .source_path
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf);

    let (ext, kind) = if lifecycle.lossy_source
        || lifecycle.source_path.is_none()
        || !matches!(
            lifecycle.opened_format,
            FormatId::Docx
                | FormatId::Dotx
                | FormatId::Docm
                | FormatId::Dotm
                | FormatId::Markdown
                | FormatId::Odt
                | FormatId::Fodt
                | FormatId::Hwpx
        ) {
        ("docx", FileDialogKind::SaveAs)
    } else if lifecycle.opened_format == FormatId::Markdown {
        ("md", FileDialogKind::SaveAsMarkdown)
    } else if lifecycle.opened_format == FormatId::Odt {
        ("odt", FileDialogKind::SaveAsOdt)
    } else if lifecycle.opened_format == FormatId::Fodt {
        ("fodt", FileDialogKind::SaveAsFodt)
    } else if lifecycle.opened_format == FormatId::Hwpx {
        ("hwpx", FileDialogKind::SaveAsHwpx)
    } else if lifecycle.opened_format == FormatId::Dotx {
        ("dotx", FileDialogKind::SaveAs)
    } else if lifecycle.opened_format == FormatId::Docm {
        ("docm", FileDialogKind::SaveAs)
    } else if lifecycle.opened_format == FormatId::Dotm {
        ("dotm", FileDialogKind::SaveAs)
    } else {
        ("docx", FileDialogKind::SaveAs)
    };

    let stem = current_doc_stem(
        lifecycle.source_path.as_deref(),
        lifecycle.display_name.as_deref(),
    );
    DefaultSaveTarget {
        directory: dir,
        file_name: format!("{stem}.{ext}"),
        kind,
    }
}

/// Computes default export filename matching the current document stem and target extension.
#[must_use]
pub fn default_export_target(session: &EditorSession, ext: &str) -> DefaultSaveTarget {
    let lifecycle = session.lifecycle();
    let dir = lifecycle
        .source_path
        .as_deref()
        .and_then(Path::parent)
        .map(Path::to_path_buf);
    let stem = current_doc_stem(
        lifecycle.source_path.as_deref(),
        lifecycle.display_name.as_deref(),
    );
    let kind = match ext.to_ascii_lowercase().as_str() {
        "pdf" => FileDialogKind::ExportPdf,
        "odt" => FileDialogKind::ExportOdt,
        "fodt" => FileDialogKind::ExportFodt,
        "hwpx" => FileDialogKind::ExportHwpx,
        "rtf" => FileDialogKind::ExportRtf,
        "txt" => FileDialogKind::ExportTxt,
        "html" | "htm" => FileDialogKind::ExportHtml,
        "epub" => FileDialogKind::ExportEpub,
        _ => FileDialogKind::ExportMarkdown,
    };
    DefaultSaveTarget {
        directory: dir,
        file_name: format!("{stem}.{ext}"),
        kind,
    }
}

pub(super) fn current_doc_stem(source_path: Option<&Path>, display_name: Option<&str>) -> String {
    let from_path = source_path
        .and_then(Path::file_stem)
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty());
    if let Some(stem) = from_path {
        return stem.to_owned();
    }
    if let Some(name) = display_name.map(str::trim).filter(|s| !s.is_empty()) {
        return Path::new(name)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Untitled")
            .to_owned();
    }
    "Untitled".to_owned()
}

/// Scans `profile` templates for the default active language subfolder (`"en-US"`), gated by `sandbox`.
#[must_use]
pub fn scan_personal_templates(profile: &ProfilePaths, sandbox: &PathSandbox) -> Vec<PathBuf> {
    scan_personal_templates_for_language(profile, sandbox, "en-US")
}

pub(super) fn collect_dotx_in_dir(
    dir: &Path,
    sandbox: &PathSandbox,
    skip_normal_dotx: bool,
    out: &mut Vec<PathBuf>,
) {
    if sandbox.is_confined() && sandbox.resolve_read_dir(dir).is_err() {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_PERSONAL_TEMPLATES {
            break;
        }
        let path = entry.path();
        let is_dotx = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("dotx"));
        if !is_dotx {
            continue;
        }
        if skip_normal_dotx
            && path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("Normal.dotx"))
        {
            continue;
        }
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file())
            && (!sandbox.is_confined() || sandbox.resolve_read_path(&path).is_ok())
        {
            out.push(path);
        }
    }
}

/// Scans `<profile>/Templates/<lang_folder>` (plus legacy non-`Normal.dotx` files in root `Templates/`)
/// for readable `.dotx` personal templates allowed by `sandbox`.
#[must_use]
pub fn scan_personal_templates_for_language(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
    lang_tag: &str,
) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let lang_dir = profile.locale_templates_dir(lang_tag);
    collect_dotx_in_dir(&lang_dir, sandbox, false, &mut found);

    let has_locale_normal = found.iter().any(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("Normal.dotx"))
    });
    let root_dir = profile.templates_dir();
    if root_dir != lang_dir {
        collect_dotx_in_dir(&root_dir, sandbox, has_locale_normal, &mut found);
    }

    found.sort();
    found.dedup();
    found.truncate(MAX_PERSONAL_TEMPLATES);
    found
}
