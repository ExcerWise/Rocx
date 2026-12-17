#![forbid(unsafe_code)]

//! Native OS integrations for `rfd` file dialogs, `arboard` rich clipboard, and SDI window launch.

use std::borrow::Cow;
use std::ffi::OsString;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Command;

use gpui_kit::Window;
use image::codecs::png::PngEncoder;
use image::{ExtendedColorType, ImageEncoder as _, ImageFormat, ImageReader};
use rocx_commands::{
    ChromeMode, ClipboardPayload, CommandOutcome, CommandRequest, EditorSession,
    MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_IMAGE_BYTES, PasteMode, PathSandbox,
};
use rocx_contracts::CommandId;
use rocx_i18n::Locale;
use rocx_io::FormatId;
use rocx_layout::limits::{MAX_IMAGE_ALLOC_BYTES, MAX_IMAGE_DIMENSION_PX};
use rocx_sandbox::RetryTier;
use rocx_store::TemplateUpdateOutcome;
use serde_json::{Map, Value, json};
use thiserror::Error;

use crate::profile::{
    ProfilePaths, sync_profile_custom_dictionary, sync_profile_proofing_settings,
};
use crate::state::{DocumentWindowState, PendingSandboxRetry};

const MAX_PERSONAL_TEMPLATES: usize = 256;
const START_FRAGMENT_MARKER: &str = "<!--StartFragment-->";
const END_FRAGMENT_MARKER: &str = "<!--EndFragment-->";
const BASE64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Dialog classification determining native filter specs and default paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileDialogKind {
    Open,
    SaveAs,
    SaveAsMarkdown,
    SaveAsOdt,
    SaveAsFodt,
    SaveAsHwpx,
    SaveAsTemplate,
    ExportMarkdown,
    ExportOdt,
    ExportFodt,
    ExportHwpx,
    ExportPdf,
    ExportRedactedPdf,
    ExportRtf,
    ExportTxt,
    ExportHtml,
    ExportEpub,
    InsertImage,
    ReplaceImage,
    WatermarkImage,
    ImportStyles,
    NewFromTemplate,
    CompareDocx,
    MergeDocx,
    Concordance,
    MasterSubDoc,
    MasterTemplate,
    OleAttachment,
    EmbeddedMedia,
    MediaPoster,
    ExtractMedia,
    InstallDictionary,
    InstallDictionaryDic,
    InstallCompliancePack,
    ImportEditionLicense,
    MailMergeData,
}

/// Static native OS file filter entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileFilterSpec {
    pub label: &'static str,
    pub extensions: &'static [&'static str],
}

const OPEN_FILTERS: &[FileFilterSpec] = &[
    FileFilterSpec {
        label: "Supported Documents",
        extensions: rocx_io::registry::DOCUMENT_EXTENSIONS,
    },
    FileFilterSpec {
        label: "Word Document",
        extensions: &["docx", "docm"],
    },
    FileFilterSpec {
        label: "Word Template",
        extensions: &["dotx", "dotm"],
    },
    FileFilterSpec {
        label: "Word 97-2003 Document",
        extensions: &["doc"],
    },
    FileFilterSpec {
        label: "OpenDocument Text",
        extensions: &["odt"],
    },
    FileFilterSpec {
        label: "Flat OpenDocument Text",
        extensions: &["fodt"],
    },
    FileFilterSpec {
        label: "Hancom Hangul",
        extensions: &["hwpx"],
    },
    FileFilterSpec {
        label: "Rich Text Format",
        extensions: &["rtf"],
    },
    FileFilterSpec {
        label: "Plain Text",
        extensions: &["txt"],
    },
    FileFilterSpec {
        label: "Web Page (HTML)",
        extensions: &["html", "htm"],
    },
    FileFilterSpec {
        label: "EPUB E-Book",
        extensions: &["epub"],
    },
    FileFilterSpec {
        label: "WordPerfect Document",
        extensions: &["wpd", "wp", "wp5", "wp6"],
    },
    FileFilterSpec {
        label: "Markdown",
        extensions: &["md", "markdown"],
    },
    FileFilterSpec {
        label: "PDF Document",
        extensions: &["pdf"],
    },
];

const SAVE_AS_FILTERS: &[FileFilterSpec] = &[
    FileFilterSpec {
        label: "Word Document",
        extensions: &["docx"],
    },
    FileFilterSpec {
        label: "OpenDocument Text",
        extensions: &["odt"],
    },
    FileFilterSpec {
        label: "Flat OpenDocument Text",
        extensions: &["fodt"],
    },
    FileFilterSpec {
        label: "Hancom Hangul",
        extensions: &["hwpx"],
    },
    FileFilterSpec {
        label: "Markdown Document",
        extensions: &["md", "markdown"],
    },
    FileFilterSpec {
        label: "Word Template",
        extensions: &["dotx"],
    },
];

const SAVE_AS_MD_FILTERS: &[FileFilterSpec] = &[
    FileFilterSpec {
        label: "Markdown Document",
        extensions: &["md", "markdown"],
    },
    FileFilterSpec {
        label: "Word Document",
        extensions: &["docx"],
    },
    FileFilterSpec {
        label: "OpenDocument Text",
        extensions: &["odt"],
    },
    FileFilterSpec {
        label: "Flat OpenDocument Text",
        extensions: &["fodt"],
    },
    FileFilterSpec {
        label: "Hancom Hangul",
        extensions: &["hwpx"],
    },
    FileFilterSpec {
        label: "Word Template",
        extensions: &["dotx"],
    },
];

const SAVE_AS_ODT_FILTERS: &[FileFilterSpec] = &[
    FileFilterSpec {
        label: "OpenDocument Text",
        extensions: &["odt"],
    },
    FileFilterSpec {
        label: "Flat OpenDocument Text",
        extensions: &["fodt"],
    },
    FileFilterSpec {
        label: "Hancom Hangul",
        extensions: &["hwpx"],
    },
    FileFilterSpec {
        label: "Word Document",
        extensions: &["docx"],
    },
    FileFilterSpec {
        label: "Markdown Document",
        extensions: &["md", "markdown"],
    },
    FileFilterSpec {
        label: "Word Template",
        extensions: &["dotx"],
    },
];

const SAVE_AS_FODT_FILTERS: &[FileFilterSpec] = &[
    FileFilterSpec {
        label: "Flat OpenDocument Text",
        extensions: &["fodt"],
    },
    FileFilterSpec {
        label: "OpenDocument Text",
        extensions: &["odt"],
    },
    FileFilterSpec {
        label: "Hancom Hangul",
        extensions: &["hwpx"],
    },
    FileFilterSpec {
        label: "Word Document",
        extensions: &["docx"],
    },
    FileFilterSpec {
        label: "Markdown Document",
        extensions: &["md", "markdown"],
    },
    FileFilterSpec {
        label: "Word Template",
        extensions: &["dotx"],
    },
];

const SAVE_AS_HWPX_FILTERS: &[FileFilterSpec] = &[
    FileFilterSpec {
        label: "Hancom Hangul",
        extensions: &["hwpx"],
    },
    FileFilterSpec {
        label: "Word Document",
        extensions: &["docx"],
    },
    FileFilterSpec {
        label: "OpenDocument Text",
        extensions: &["odt"],
    },
    FileFilterSpec {
        label: "Flat OpenDocument Text",
        extensions: &["fodt"],
    },
    FileFilterSpec {
        label: "Markdown Document",
        extensions: &["md", "markdown"],
    },
    FileFilterSpec {
        label: "Word Template",
        extensions: &["dotx"],
    },
];

const TEMPLATE_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Word Template",
    extensions: &["dotx"],
}];

const EXPORT_MD_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Markdown Document",
    extensions: &["md", "markdown"],
}];

const EXPORT_ODT_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "OpenDocument Text",
    extensions: &["odt"],
}];

const EXPORT_FODT_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Flat OpenDocument Text",
    extensions: &["fodt"],
}];

const EXPORT_HWPX_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Hancom Hangul",
    extensions: &["hwpx"],
}];

const EXPORT_PDF_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "PDF Document",
    extensions: &["pdf"],
}];

const EXPORT_RTF_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Rich Text Format",
    extensions: &["rtf"],
}];

const EXPORT_TXT_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Plain Text",
    extensions: &["txt"],
}];

const EXPORT_HTML_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Web Page (HTML)",
    extensions: &["html", "htm"],
}];

const EXPORT_EPUB_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "EPUB E-Book",
    extensions: &["epub"],
}];

const IMAGE_FILTERS: &[FileFilterSpec] = &[
    FileFilterSpec {
        label: "Image Files",
        extensions: &[
            "png", "jpg", "jpeg", "gif", "bmp", "tif", "tiff", "webp", "jxl", "svg",
        ],
    },
    FileFilterSpec {
        label: "PNG Image",
        extensions: &["png"],
    },
    FileFilterSpec {
        label: "JPEG Image",
        extensions: &["jpg", "jpeg"],
    },
    FileFilterSpec {
        label: "JPEG XL Image",
        extensions: &["jxl"],
    },
    FileFilterSpec {
        label: "SVG Vector",
        extensions: &["svg"],
    },
];

const IMPORT_STYLES_FILTERS: &[FileFilterSpec] = &[
    FileFilterSpec {
        label: "Word Template",
        extensions: &["dotx"],
    },
    FileFilterSpec {
        label: "Word Document",
        extensions: &["docx"],
    },
];

const COMPARE_DOCX_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Word Document",
    extensions: &["docx"],
}];

const CONCORDANCE_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Concordance Files",
    extensions: &["txt", "tsv"],
}];

const MAIL_MERGE_DATA_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Mail Merge Data Sources (CSV, TSV, JSON)",
    extensions: &["csv", "tsv", "json", "txt"],
}];

const OLE_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Inert Attachments",
    extensions: &[
        "pdf", "xlsx", "pptx", "docx", "csv", "txt", "json", "xml", "zip", "rtf", "odt",
    ],
}];

const MEDIA_FILTERS: &[FileFilterSpec] = &[
    FileFilterSpec {
        label: "Audio & Video Files",
        extensions: &["mp4", "webm", "mp3", "wav", "ogg"],
    },
    FileFilterSpec {
        label: "Video Files",
        extensions: &["mp4", "webm"],
    },
    FileFilterSpec {
        label: "Audio Files",
        extensions: &["mp3", "wav", "ogg"],
    },
];

const EXTRACT_MEDIA_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Embedded Attachments & Media",
    extensions: &[
        "pdf", "xlsx", "pptx", "docx", "csv", "txt", "json", "xml", "zip", "rtf", "odt", "mp4",
        "webm", "mp3", "wav", "ogg",
    ],
}];

const COMPLIANCE_PACK_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Compliance Rule Package (.json)",
    extensions: &["json"],
}];

const EDITION_LICENSE_FILTERS: &[FileFilterSpec] = &[
    FileFilterSpec {
        label: "License Files (.rocxlic, .json)",
        extensions: &["rocxlic", "json"],
    },
    FileFilterSpec {
        label: "All Files",
        extensions: &["*"],
    },
];

const DICTIONARY_FILTERS: &[FileFilterSpec] = &[
    FileFilterSpec {
        label: "Hunspell Dictionary (.aff, .dic)",
        extensions: &["aff", "dic"],
    },
    FileFilterSpec {
        label: "Hunspell Affix (.aff)",
        extensions: &["aff"],
    },
    FileFilterSpec {
        label: "Hunspell Wordlist (.dic)",
        extensions: &["dic"],
    },
];

const DICTIONARY_DIC_FILTERS: &[FileFilterSpec] = &[FileFilterSpec {
    label: "Hunspell Wordlist (.dic)",
    extensions: &["dic"],
}];

/// Suggested initial directory and filename for Save As / Export dialogs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultSaveTarget {
    pub directory: Option<PathBuf>,
    pub file_name: String,
    pub kind: FileDialogKind,
}

/// Safe non-shell argument specification for spawning a sibling SDI `rocx` window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SdiLaunchSpec {
    pub profile_dir: PathBuf,
    pub open_path: Option<PathBuf>,
    pub open_as_copy: Option<PathBuf>,
    pub new_from_template: Option<PathBuf>,
    pub edit_template: bool,
    pub locale: Option<Locale>,
    pub chrome_mode: Option<ChromeMode>,
    pub confined: bool,
    pub read_roots: Vec<PathBuf>,
    pub write_roots: Vec<PathBuf>,
}

/// Errors returned by native clipboard, file dialog, sandbox, or SDI launcher helpers.
#[derive(Debug, Error)]
pub enum NativeIoError {
    #[error("OS clipboard unavailable: {0}")]
    ClipboardUnavailable(String),
    #[error("clipboard payload exceeds safety cap: {0}")]
    PayloadTooLarge(String),
    #[error("invalid image payload: {0}")]
    InvalidImage(String),
    #[error("path blocked by sandbox policy: {0}")]
    SandboxBlocked(String),
    #[error("command execution failed: {0}")]
    Command(String),
    #[error("sandboxed document load failed: {}", .0.detail)]
    SandboxLoadFailed(PendingSandboxRetry),
    #[error("failed to launch new SDI window: {0}")]
    SpawnFailed(String),
}

/// Abstract OS clipboard backend enabling deterministic in-memory tests alongside `arboard`.
pub trait OsClipboardBackend {
    fn read_payload(&mut self) -> Result<ClipboardPayload, NativeIoError>;
    fn write_payload(&mut self, payload: &ClipboardPayload) -> Result<(), NativeIoError>;
}

/// Live desktop clipboard adapter backed by `arboard`.
#[derive(Debug, Default, Clone, Copy)]
pub struct ArboardClipboard;

impl OsClipboardBackend for ArboardClipboard {
    fn read_payload(&mut self) -> Result<ClipboardPayload, NativeIoError> {
        let mut clip = arboard::Clipboard::new()
            .map_err(|err| NativeIoError::ClipboardUnavailable(err.to_string()))?;

        let plain_text = read_bounded_clipboard_text(&mut clip)?;
        let word_html = read_bounded_clipboard_html(&mut clip)?;
        let png_bytes = read_bounded_clipboard_image(&mut clip)?;

        Ok(ClipboardPayload {
            plain_text,
            word_html,
            ooxml_fragment: None,
            png_bytes,
        })
    }

    fn write_payload(&mut self, payload: &ClipboardPayload) -> Result<(), NativeIoError> {
        validate_clipboard_payload_bounds(payload)?;
        let mut clip = arboard::Clipboard::new()
            .map_err(|err| NativeIoError::ClipboardUnavailable(err.to_string()))?;

        if let Some(png) = payload.png_bytes.as_deref() {
            let (width, height, rgba) = png_to_rgba_image(png)?;
            let img = arboard::ImageData {
                width,
                height,
                bytes: Cow::Owned(rgba),
            };
            return clip
                .set()
                .image(img)
                .map_err(|err| NativeIoError::ClipboardUnavailable(err.to_string()));
        }

        if let Some(html) = payload.word_html.as_deref() {
            let fragment = extract_html_fragment(html);
            return clip
                .set()
                .html(fragment, payload.plain_text.as_deref())
                .map_err(|err| NativeIoError::ClipboardUnavailable(err.to_string()));
        }

        if let Some(text) = payload.plain_text.as_deref() {
            return clip
                .set()
                .text(text)
                .map_err(|err| NativeIoError::ClipboardUnavailable(err.to_string()));
        }

        Ok(())
    }
}

fn map_optional_clipboard_error(err: arboard::Error) -> Result<(), NativeIoError> {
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

fn read_bounded_clipboard_text(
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

fn normalize_bounded_clipboard_text(raw: String) -> Result<Option<String>, NativeIoError> {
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

fn read_bounded_clipboard_html(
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

fn read_bounded_clipboard_image(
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

fn validate_clipboard_payload_bounds(payload: &ClipboardPayload) -> Result<(), NativeIoError> {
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

fn strip_cf_html_header(raw: &str) -> String {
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

fn ensure_paste_mode(mut req: CommandRequest, mode: PasteMode) -> CommandRequest {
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

fn inject_payload_fields(obj: &mut Map<String, Value>, payload: &ClipboardPayload) {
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

fn os_matches_session_clipboard(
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

fn png_contents_equal(lhs: &[u8], rhs: &[u8]) -> bool {
    if lhs == rhs {
        return true;
    }
    match (png_to_rgba_image(lhs), png_to_rgba_image(rhs)) {
        (Ok(left), Ok(right)) => left == right,
        _ => false,
    }
}

fn normalized_html_opt(raw: Option<&str>) -> Option<&str> {
    raw.map(extract_html_fragment).filter(|s| !s.is_empty())
}

fn encode_base64(bytes: &[u8]) -> String {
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
        FileDialogKind::InstallCompliancePack => COMPLIANCE_PACK_FILTERS,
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

fn current_doc_stem(source_path: Option<&Path>, display_name: Option<&str>) -> String {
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

fn collect_dotx_in_dir(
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

/// Builds an OS-parented [`rfd::AsyncFileDialog`] configured for `kind`.
pub fn build_async_file_dialog(
    kind: FileDialogKind,
    title: &str,
    default_dir: Option<&Path>,
    default_name: Option<&str>,
    parent: Option<&Window>,
) -> rfd::AsyncFileDialog {
    let mut dialog = rfd::AsyncFileDialog::new().set_title(title);
    for filter in file_filters_for_kind(kind) {
        dialog = dialog.add_filter(filter.label, filter.extensions);
    }
    if let Some(dir) = default_dir
        && dir.is_dir()
    {
        dialog = dialog.set_directory(dir);
    }
    if let Some(name) = default_name
        && !name.is_empty()
    {
        dialog = dialog.set_file_name(name);
    }
    if let Some(win) = parent {
        dialog = dialog.set_parent(win);
    }
    dialog
}

/// Executes `file.open` obeying `session.sandbox()` and updating recent files + template banner state.
pub fn execute_open_file(
    state: &mut DocumentWindowState,
    path: &Path,
) -> Result<TemplateUpdateOutcome, NativeIoError> {
    execute_open_file_with_retry(state, path, RetryTier::Standard, false)
}

/// Executes `file.open` using an explicit sandbox resource tier and embedded-media mode.
///
/// On a sandbox worker failure (`TimedOut`, `MemoryLimitExceeded`, `WorkerCrashed`,
/// `SandboxUnavailable`, `ProtocolViolation`), leaves the currently active document untouched,
/// records [`PendingSandboxRetry`] on `state`, and returns [`NativeIoError::SandboxLoadFailed`].
pub fn execute_open_file_with_retry(
    state: &mut DocumentWindowState,
    path: &Path,
    tier: RetryTier,
    skip_embedded_media: bool,
) -> Result<TemplateUpdateOutcome, NativeIoError> {
    execute_open_file_internal(state, path, tier, skip_embedded_media, false)
}

/// Executes `file.open` as an untitled, unbound copy obeying `session.sandbox()` without adding to `recent_files`.
pub fn execute_open_file_as_copy(
    state: &mut DocumentWindowState,
    path: &Path,
) -> Result<TemplateUpdateOutcome, NativeIoError> {
    if std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(NativeIoError::SandboxBlocked(format!(
            "symbolic links are not permitted: {}",
            path.display()
        )));
    }
    execute_open_file_internal(state, path, RetryTier::Standard, false, true)
}

fn execute_open_file_internal(
    state: &mut DocumentWindowState,
    path: &Path,
    tier: RetryTier,
    skip_embedded_media: bool,
    open_as_copy: bool,
) -> Result<TemplateUpdateOutcome, NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_read_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;

    let mut params = serde_json::Map::new();
    params.insert(
        "path".to_owned(),
        Value::String(resolved.to_string_lossy().into_owned()),
    );
    params.insert(
        "templateMode".to_owned(),
        Value::String("editTemplate".to_owned()),
    );
    if open_as_copy {
        params.insert("openAsCopy".to_owned(), Value::Bool(true));
    }
    params.insert(
        "sandboxTier".to_owned(),
        Value::String(match tier {
            RetryTier::Standard => "standard".to_owned(),
            RetryTier::Elevated => "elevated".to_owned(),
        }),
    );
    params.insert(
        "skipEmbeddedMedia".to_owned(),
        Value::Bool(skip_embedded_media),
    );
    if let Some(tpl_dir) = confined_templates_dir(&state.profile, state.session.sandbox()) {
        params.insert(
            "templatesDir".to_owned(),
            Value::String(tpl_dir.to_string_lossy().into_owned()),
        );
    }

    let cmd_id =
        CommandId::new("file.open").map_err(|err| NativeIoError::Command(err.to_string()))?;
    let outcome = match state
        .session
        .execute_command(CommandRequest::new(cmd_id, Value::Object(params)))
    {
        Ok(outcome) => outcome,
        Err(rocx_commands::CommandError::SandboxLoadFailed(sb_err)) => {
            let retry = PendingSandboxRetry {
                path: resolved,
                kind: sb_err.kind,
                detail: sb_err.detail,
                last_tier: tier,
                skip_embedded_media,
            };
            state.pending_sandbox_retry = Some(retry.clone());
            state.dismissed_banners.sandbox_load_failed = false;
            return Err(NativeIoError::SandboxLoadFailed(retry));
        }
        Err(err) => return Err(NativeIoError::Command(err.to_string())),
    };

    state.pending_sandbox_retry = None;
    state.dismissed_banners.sandbox_load_failed = false;
    let _ = sync_profile_custom_dictionary(&state.profile, &mut state.session);
    sync_profile_proofing_settings(&state.settings, &mut state.session);
    state.template_update = parse_template_update_from_outcome(&outcome.data);
    state.dismissed_banners.template_consent = false;
    state.dismissed_banners.lossy_import = false;
    state.close_confirmed = false;
    state.pending_markdown_save = None;
    state.pending_odt_save = None;
    state.last_master_offer_evaluated_doc_id = None;
    state.chrome.active_dialog = crate::state::ActiveDialog::None;

    if !open_as_copy {
        record_recent_file_if_allowed(state, resolved);
    }
    Ok(state.template_update.clone())
}

/// Opens a new document from `Normal.dotx` for the active language (falling back cleanly when sandboxed).
pub fn execute_new_blank_document(state: &mut DocumentWindowState) -> Result<(), NativeIoError> {
    let lang_tag = state.effective_template_lang_tag();
    let tpl_dir_opt =
        confined_templates_dir_for_language(&state.profile, state.session.sandbox(), lang_tag);
    let mut params = Map::new();
    params.insert("lang".to_owned(), Value::String(lang_tag.to_owned()));
    if let Some(tpl_dir) = tpl_dir_opt {
        params.insert(
            "templatesDir".to_owned(),
            Value::String(tpl_dir.to_string_lossy().into_owned()),
        );
    }
    let cmd_id = CommandId::new("file.newFromTemplate")
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    if state
        .session
        .execute_command(CommandRequest::new(cmd_id, Value::Object(params)))
        .is_ok()
    {
        finalize_new_document_state(state);
        return Ok(());
    }
    let cmd_id =
        CommandId::new("file.newBlank").map_err(|err| NativeIoError::Command(err.to_string()))?;
    state
        .session
        .execute_command(CommandRequest::new(cmd_id, json!({})))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    finalize_new_document_state(state);
    Ok(())
}

/// Creates a new untitled document from a `.dotx` template obeying `session.sandbox()`.
pub fn execute_new_from_template(
    state: &mut DocumentWindowState,
    template_path: &Path,
) -> Result<(), NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_read_path(template_path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let cmd_id = CommandId::new("file.newFromTemplate")
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({ "path": resolved.to_string_lossy() }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    finalize_new_document_state(state);
    Ok(())
}

fn finalize_new_document_state(state: &mut DocumentWindowState) {
    let _ = sync_profile_custom_dictionary(&state.profile, &mut state.session);
    sync_profile_proofing_settings(&state.settings, &mut state.session);
    state.template_update = TemplateUpdateOutcome::NoAttachedTemplate;
    state.dismissed_banners = crate::state::BannerDismissals::default();
    state.close_confirmed = false;
    state.pending_markdown_save = None;
    state.pending_odt_save = None;
    state.last_master_offer_evaluated_doc_id = None;
    state.chrome.active_dialog = crate::state::ActiveDialog::None;
}

/// Detailed result returned by direct save and Save As operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveOutcome {
    pub path: PathBuf,
    pub synced_from_markdown: bool,
    pub synced_from_odt: bool,
    pub stripped_categories: Vec<String>,
}

fn parse_save_outcome(data: &Value, fallback_path: PathBuf) -> SaveOutcome {
    let path = data["path"].as_str().map_or(fallback_path, PathBuf::from);
    let synced_from_markdown = data["syncedFromMarkdown"].as_bool().unwrap_or(false);
    let synced_from_odt = data["syncedFromOdt"].as_bool().unwrap_or(false);
    let stripped_categories = data["strippedCategories"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|v| v.as_str().map(ToOwned::to_owned))
                .collect()
        })
        .unwrap_or_default();
    SaveOutcome {
        path,
        synced_from_markdown,
        synced_from_odt,
        stripped_categories,
    }
}

/// Executes direct `file.save` when bound to `.docx`/`.dotx`/`.md`/`.odt` under `session.sandbox()`,
/// returning detailed post-save metadata.
pub fn execute_save_direct_detailed(
    state: &mut DocumentWindowState,
) -> Result<SaveOutcome, NativeIoError> {
    let Some(source) = state.session.lifecycle().source_path.clone() else {
        return Err(NativeIoError::Command(
            "document requires Save As before saving".to_owned(),
        ));
    };
    let _ = state
        .session
        .sandbox()
        .resolve_write_path(&source)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let cmd_id =
        CommandId::new("file.save").map_err(|err| NativeIoError::Command(err.to_string()))?;
    let outcome = state
        .session
        .execute_command(CommandRequest::new(cmd_id, json!({})))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    Ok(parse_save_outcome(&outcome.data, source))
}

/// Executes direct `file.save` when bound to `.docx`/`.dotx`/`.md`/`.odt` under `session.sandbox()`.
pub fn execute_save_direct(state: &mut DocumentWindowState) -> Result<PathBuf, NativeIoError> {
    execute_save_direct_detailed(state).map(|outcome| outcome.path)
}

/// Executes `file.saveAs` obeying `session.sandbox()`, updating recent files, and returning
/// detailed post-save metadata.
pub fn execute_save_as_detailed(
    state: &mut DocumentWindowState,
    path: &Path,
    as_template: bool,
) -> Result<SaveOutcome, NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_write_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let is_dotx = as_template
        || resolved
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("dotx"));
    let format = if is_dotx {
        "dotx"
    } else if is_markdown_path(&resolved) {
        "markdown"
    } else if is_odt_path(&resolved) {
        "odt"
    } else if is_fodt_path(&resolved) {
        "fodt"
    } else if is_hwpx_path(&resolved) {
        "hwpx"
    } else {
        "docx"
    };
    let cmd_id =
        CommandId::new("file.saveAs").map_err(|err| NativeIoError::Command(err.to_string()))?;
    let outcome = state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({
                "path": resolved.to_string_lossy(),
                "format": format,
            }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    state.dismissed_banners.lossy_import = false;
    let save_outcome = parse_save_outcome(&outcome.data, resolved);
    record_recent_file_if_allowed(state, save_outcome.path.clone());
    Ok(save_outcome)
}

/// Executes `file.saveAs` obeying `session.sandbox()` and updating recent files.
pub fn execute_save_as(
    state: &mut DocumentWindowState,
    path: &Path,
    as_template: bool,
) -> Result<PathBuf, NativeIoError> {
    execute_save_as_detailed(state, path, as_template).map(|outcome| outcome.path)
}

/// Executes non-destructive `file.export` (`.md`, `.odt`, or `.pdf`) obeying `session.sandbox()`.
pub fn execute_export(
    state: &mut DocumentWindowState,
    path: &Path,
    format: &str,
) -> Result<PathBuf, NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_write_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let cmd_id =
        CommandId::new("file.export").map_err(|err| NativeIoError::Command(err.to_string()))?;
    let outcome = state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({
                "path": resolved.to_string_lossy(),
                "format": format,
            }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    let written = outcome.data["path"]
        .as_str()
        .map_or(resolved, PathBuf::from);
    record_desktop_export_telemetry(state, format, &outcome.data);
    Ok(written)
}

fn record_desktop_export_telemetry(
    state: &DocumentWindowState,
    target_format: &str,
    data: &Value,
) {
    let diagnostics: rocx_contracts::FidelityDiagnostics = data
        .get("diagnostics")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default();
    if !target_format.eq_ignore_ascii_case("pdf") && diagnostics.is_empty() {
        return;
    }
    let page_count = data
        .get("pageCount")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(0);
    let source_format = state.session.lifecycle().opened_format.as_str();
    let Some(log_dir) = rocx_recovery::resolve_telemetry_log_dir(Some(state.profile.root())) else {
        return;
    };
    let record = rocx_contracts::TelemetryLogRecord::new(
        rocx_contracts::TelemetryOperation::PdfExport,
        source_format,
        target_format,
        page_count,
        &diagnostics,
    );
    let _ = rocx_recovery::append_telemetry_record(&log_dir, &record);
}

/// Export format metadata entry for the multi-format Batch Export dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BatchExportFormat {
    pub id: &'static str,
    pub ext: &'static str,
    pub label_key: &'static str,
}

/// All export formats supported by [`execute_batch_export`].
pub const BATCH_EXPORT_FORMATS: &[BatchExportFormat] = &[
    BatchExportFormat {
        id: "md",
        ext: "md",
        label_key: "toolbar.exportMarkdown",
    },
    BatchExportFormat {
        id: "odt",
        ext: "odt",
        label_key: "toolbar.exportOdt",
    },
    BatchExportFormat {
        id: "fodt",
        ext: "fodt",
        label_key: "toolbar.exportFodt",
    },
    BatchExportFormat {
        id: "hwpx",
        ext: "hwpx",
        label_key: "toolbar.exportHwpx",
    },
    BatchExportFormat {
        id: "rtf",
        ext: "rtf",
        label_key: "toolbar.exportRtf",
    },
    BatchExportFormat {
        id: "txt",
        ext: "txt",
        label_key: "toolbar.exportTxt",
    },
    BatchExportFormat {
        id: "html",
        ext: "html",
        label_key: "toolbar.exportHtml",
    },
    BatchExportFormat {
        id: "epub",
        ext: "epub",
        label_key: "toolbar.exportEpub",
    },
    BatchExportFormat {
        id: "pdf",
        ext: "pdf",
        label_key: "toolbar.exportPdf",
    },
];

/// Summary returned by [`execute_batch_export`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BatchExportReport {
    pub written: Vec<PathBuf>,
    pub errors: Vec<(String, String)>,
}

/// Derives the default directory to pre-populate for batch export.
#[must_use]
pub fn default_batch_export_dir(session: &EditorSession) -> Option<PathBuf> {
    session
        .lifecycle()
        .source_path
        .as_deref()
        .and_then(Path::parent)
        .filter(|p| p.is_dir())
        .map(Path::to_path_buf)
}

/// Exports the active document into `target_dir` for every selected format ID in [`BATCH_EXPORT_FORMATS`].
pub fn execute_batch_export(
    state: &mut DocumentWindowState,
    target_dir: &Path,
    formats: &[&str],
) -> Result<BatchExportReport, NativeIoError> {
    if formats.is_empty() {
        return Err(NativeIoError::Command(
            "select at least one export format".to_owned(),
        ));
    }
    if !target_dir.is_dir() {
        return Err(NativeIoError::Command(format!(
            "target folder does not exist: {}",
            target_dir.display()
        )));
    }
    let lifecycle = state.session.lifecycle();
    let stem = current_doc_stem(
        lifecycle.source_path.as_deref(),
        lifecycle.display_name.as_deref(),
    );
    let mut report = BatchExportReport::default();
    for spec in BATCH_EXPORT_FORMATS {
        if !formats.iter().any(|f| f.eq_ignore_ascii_case(spec.id)) {
            continue;
        }
        let dest = target_dir.join(format!("{stem}.{}", spec.ext));
        match execute_export(state, &dest, spec.id) {
            Ok(written) => report.written.push(written),
            Err(err) => report.errors.push((spec.id.to_owned(), err.to_string())),
        }
    }
    Ok(report)
}

/// Executes `image.insert` obeying `session.sandbox()` and supplying exact image MIME type.
pub fn execute_insert_image(
    state: &mut DocumentWindowState,
    path: &Path,
) -> Result<(), NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_read_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let content_type = image_mime_for_path(&resolved)?;
    let cmd_id =
        CommandId::new("image.insert").map_err(|err| NativeIoError::Command(err.to_string()))?;
    state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({
                "path": resolved.to_string_lossy(),
                "contentType": content_type,
            }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    Ok(())
}

/// Executes `image.replace` obeying `session.sandbox()` and supplying exact image MIME type.
pub fn execute_replace_image(
    state: &mut DocumentWindowState,
    path: &Path,
    preserve_size: bool,
) -> Result<(), NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_read_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let content_type = image_mime_for_path(&resolved)?;
    let cmd_id =
        CommandId::new("image.replace").map_err(|err| NativeIoError::Command(err.to_string()))?;
    state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({
                "path": resolved.to_string_lossy(),
                "contentType": content_type,
                "preserveSize": preserve_size,
            }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    Ok(())
}

/// Executes `style.importFromTemplate` obeying `session.sandbox()`.
pub fn execute_import_styles(
    state: &mut DocumentWindowState,
    path: &Path,
) -> Result<(), NativeIoError> {
    let resolved = state
        .session
        .sandbox()
        .resolve_read_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let cmd_id = CommandId::new("style.importFromTemplate")
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({ "path": resolved.to_string_lossy() }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    Ok(())
}

/// Executes `index.applyConcordance` obeying `session.sandbox()`.
pub fn execute_apply_concordance(
    state: &mut DocumentWindowState,
    path: &Path,
) -> Result<(), NativeIoError> {
    state
        .session
        .sandbox()
        .resolve_read_path(path)
        .map_err(|err| NativeIoError::SandboxBlocked(err.to_string()))?;
    let cmd_id = CommandId::new("index.applyConcordance")
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    state
        .session
        .execute_command(CommandRequest::new(
            cmd_id,
            json!({ "path": path.to_string_lossy() }),
        ))
        .map_err(|err| NativeIoError::Command(err.to_string()))?;
    Ok(())
}

fn image_mime_for_path(path: &Path) -> Result<&'static str, NativeIoError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => Ok("image/png"),
        Some("jpg" | "jpeg") => Ok("image/jpeg"),
        Some("gif") => Ok("image/gif"),
        Some("bmp") => Ok("image/bmp"),
        Some("tif" | "tiff") => Ok("image/tiff"),
        Some("webp") => Ok("image/webp"),
        Some("jxl") => Ok("image/jxl"),
        Some("svg") => Ok("image/svg+xml"),
        _ => Err(NativeIoError::InvalidImage(format!(
            "unsupported image extension for `{}`",
            path.display()
        ))),
    }
}

pub(crate) fn confined_templates_dir_for_language(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
    lang_tag: &str,
) -> Option<PathBuf> {
    let locale_dir = profile.locale_templates_dir(lang_tag);
    if locale_dir.join("Normal.dotx").is_file()
        && (!sandbox.is_confined() || sandbox.resolve_read_dir(&locale_dir).is_ok())
    {
        return Some(locale_dir);
    }
    confined_templates_dir(profile, sandbox)
}

pub(crate) fn confined_templates_dir(
    profile: &ProfilePaths,
    sandbox: &PathSandbox,
) -> Option<PathBuf> {
    let dir = profile.templates_dir();
    if !sandbox.is_confined() || sandbox.resolve_read_dir(&dir).is_ok() {
        Some(dir)
    } else {
        None
    }
}

fn record_recent_file_if_allowed(state: &mut DocumentWindowState, path: PathBuf) {
    state.settings.record_recent_file(path);
    let settings_path = state.profile.settings_path();
    if !state.session.sandbox().is_confined()
        || state
            .session
            .sandbox()
            .resolve_write_path(&settings_path)
            .is_ok()
    {
        let _ = state.settings.save(&settings_path);
    }
}

fn parse_template_update_from_outcome(data: &Value) -> TemplateUpdateOutcome {
    match data["templateUpdate"]["status"].as_str() {
        Some("requiresConsent") => TemplateUpdateOutcome::RequiresUserConsent {
            raw_target: data["templateUpdate"]["target"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            local_path: PathBuf::from(
                data["templateUpdate"]["localPath"]
                    .as_str()
                    .unwrap_or_default(),
            ),
        },
        Some("blocked") => TemplateUpdateOutcome::Blocked {
            raw_target: data["templateUpdate"]["target"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            policy: rocx_contracts::TemplateTargetPolicy::Invalid,
            reason: data["templateUpdate"]["reason"]
                .as_str()
                .unwrap_or("attached template blocked")
                .to_owned(),
        },
        Some("disabled") => TemplateUpdateOutcome::UpdateDisabled,
        _ => TemplateUpdateOutcome::NoAttachedTemplate,
    }
}

/// Builds an [`SdiLaunchSpec`] inheriting the active window's profile, locale, chrome mode,
/// and sandbox confinement (never inheriting parent `--control` server flags).
#[must_use]
pub fn sdi_spec_from_state(state: &DocumentWindowState) -> SdiLaunchSpec {
    let sandbox = state.session.sandbox();
    SdiLaunchSpec {
        profile_dir: state.profile.root().to_path_buf(),
        open_path: None,
        open_as_copy: None,
        new_from_template: None,
        edit_template: false,
        locale: Some(state.session.locale()),
        chrome_mode: Some(state.chrome.chrome_mode),
        confined: sandbox.is_confined(),
        read_roots: sandbox.read_roots().to_vec(),
        write_roots: sandbox.write_roots().to_vec(),
    }
}

/// Builds safe direct OS process arguments (never shell-interpolated) for spawning an SDI child.
#[must_use]
pub fn build_sdi_args(spec: &SdiLaunchSpec) -> Vec<OsString> {
    let mut args = Vec::new();
    if !spec.profile_dir.as_os_str().is_empty() {
        args.push(OsString::from("--profile-dir"));
        args.push(spec.profile_dir.as_os_str().to_os_string());
    }
    if let Some(locale) = spec.locale {
        args.push(OsString::from("--locale"));
        args.push(OsString::from(locale.bcp47_tag()));
    }
    if let Some(chrome) = spec.chrome_mode {
        args.push(OsString::from("--chrome-mode"));
        let tag = match chrome {
            ChromeMode::ModernRibbon => "modern",
            ChromeMode::ClassicMenus => "classic",
        };
        args.push(OsString::from(tag));
    }
    if spec.confined {
        args.push(OsString::from("--automation-confined"));
        for root in &spec.read_roots {
            if !root.as_os_str().is_empty() {
                args.push(OsString::from("--automation-read-root"));
                args.push(root.as_os_str().to_os_string());
            }
        }
        for root in &spec.write_roots {
            if !root.as_os_str().is_empty() {
                args.push(OsString::from("--automation-write-root"));
                args.push(root.as_os_str().to_os_string());
            }
        }
    }
    if let Some(tpl) = &spec.new_from_template {
        args.push(OsString::from("--new-from-template"));
        args.push(tpl.as_os_str().to_os_string());
    } else if let Some(copy_path) = &spec.open_as_copy {
        args.push(OsString::from("--open-as-copy"));
        args.push(copy_path.as_os_str().to_os_string());
    } else if let Some(path) = &spec.open_path {
        if spec.edit_template {
            args.push(OsString::from("--edit-template"));
        }
        args.push(OsString::from("--"));
        args.push(path.as_os_str().to_os_string());
    }
    args
}

/// Builds a [`std::process::Command`] targeting `exe` with explicit validated arguments.
#[must_use]
pub fn build_sdi_command(exe: &Path, spec: &SdiLaunchSpec) -> Command {
    let mut cmd = Command::new(exe);
    cmd.args(build_sdi_args(spec));
    cmd
}

/// Spawns a new independent SDI `rocx` window process via `std::env::current_exe()`.
pub fn spawn_sdi_window(spec: &SdiLaunchSpec) -> Result<u32, NativeIoError> {
    let exe = std::env::current_exe().map_err(|err| NativeIoError::SpawnFailed(err.to_string()))?;
    let mut cmd = build_sdi_command(&exe, spec);
    let child = cmd
        .spawn()
        .map_err(|err| NativeIoError::SpawnFailed(err.to_string()))?;
    Ok(child.id())
}

/// Builds the OS file manager command targeting `path`.
#[must_use]
pub(crate) fn build_open_folder_command(path: &Path) -> Command {
    #[cfg(target_os = "windows")]
    let mut cmd = Command::new("explorer");
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("open");
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let mut cmd = Command::new("xdg-open");
    cmd.arg(path);
    cmd
}

/// Opens an existing non-symlink directory in the platform's native file manager.
pub(crate) fn open_folder_in_file_manager(path: &Path) -> Result<(), NativeIoError> {
    if path.as_os_str().is_empty() {
        return Err(NativeIoError::Command("folder path is empty".to_owned()));
    }
    let meta = std::fs::symlink_metadata(path).map_err(|err| {
        NativeIoError::Command(format!("cannot access folder `{}`: {err}", path.display()))
    })?;
    if meta.file_type().is_symlink() {
        return Err(NativeIoError::SandboxBlocked(format!(
            "refusing to open symlinked folder `{}`",
            path.display()
        )));
    }
    if !meta.is_dir() {
        return Err(NativeIoError::Command(format!(
            "path `{}` is not a directory",
            path.display()
        )));
    }
    let mut cmd = build_open_folder_command(path);
    cmd.spawn().map_err(|err| {
        NativeIoError::Command(format!(
            "failed to launch file manager for `{}`: {err}",
            path.display()
        ))
    })?;
    Ok(())
}

fn parse_master_subdoc_raw_path(raw_target: &str) -> Result<PathBuf, String> {
    let trimmed = raw_target.trim();
    if trimmed.is_empty() {
        return Err("Linked subdocument path is empty.".to_owned());
    }
    rocx_store::decode_subdoc_target_to_path(trimmed).map_err(|err| err.to_string())
}

fn join_normalized_subdoc_path(base: &Path, relative: &Path) -> PathBuf {
    let mut out = base.to_path_buf();
    for comp in relative.components() {
        match comp {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                let can_pop = matches!(
                    out.components().next_back(),
                    Some(std::path::Component::Normal(_))
                );
                if can_pop {
                    out.pop();
                } else {
                    out.push(comp.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolves a subdocument path for two-line menu display (without checking disk existence).
#[must_use]
pub(crate) fn display_path_for_master_subdoc(
    master_source: Option<&Path>,
    raw_target: &str,
) -> PathBuf {
    match parse_master_subdoc_raw_path(raw_target) {
        Ok(path) if path.is_absolute() => path,
        Ok(path) => match master_source
            .and_then(Path::parent)
            .filter(|p| !p.as_os_str().is_empty())
        {
            Some(parent) => join_normalized_subdoc_path(parent, &path),
            None => join_normalized_subdoc_path(Path::new(""), &path),
        },
        Err(_) => PathBuf::from(raw_target.trim()),
    }
}

/// Resolves a linked `<w:subDoc>` target path against `master_source`'s parent directory,
/// decodes `file://` URIs, normalizes path separators, and verifies the target file exists.
pub(crate) fn resolve_master_subdoc_target(
    master_source: Option<&Path>,
    raw_target: &str,
) -> Result<PathBuf, String> {
    let parsed = parse_master_subdoc_raw_path(raw_target)?;
    let candidate = if parsed.is_absolute() {
        parsed
    } else {
        let trimmed = raw_target.trim();
        let parent = master_source
            .and_then(Path::parent)
            .filter(|p| !p.as_os_str().is_empty())
            .ok_or_else(|| {
                format!(
                    "Cannot resolve relative subdocument `{trimmed}` because the master document is not saved."
                )
            })?;
        join_normalized_subdoc_path(parent, &parsed)
    };

    if !candidate.exists() {
        return Err(format!(
            "Linked subdocument file not found: {}",
            candidate.display()
        ));
    }
    if !candidate.is_file() {
        return Err(format!(
            "Linked subdocument target is not a file: {}",
            candidate.display()
        ));
    }
    Ok(candidate)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rocx_commands::{
        ChromeMode, ClipboardPayload, CommandRequest, DocumentSelection, EditorSession,
        MAX_CLIPBOARD_BYTES, MAX_CLIPBOARD_IMAGE_BYTES, PasteMode, PathSandbox, SessionConfig,
    };
    use rocx_contracts::CommandId;
    use rocx_i18n::Locale;
    use rocx_io::FormatId;
    use rocx_layout::CaretPosition;
    use rocx_layout::limits::MAX_IMAGE_DIMENSION_PX;
    use rocx_store::StoryScope;
    use serde_json::json;

    use super::{
        FileDialogKind, NativeIoError, OsClipboardBackend, SdiLaunchSpec, build_sdi_args,
        default_save_target_for_session, execute_export, execute_import_styles,
        execute_insert_image, execute_new_blank_document, execute_new_from_template,
        execute_open_file, execute_replace_image, execute_save_as, execute_save_as_detailed,
        execute_save_direct, execute_save_direct_detailed, extract_html_fragment,
        file_filters_for_kind, paste_from_backend, png_to_rgba_image, rgba_image_to_png,
        scan_personal_templates, sync_copy_or_cut,
    };
    use crate::profile::{DesktopSettings, ProfilePaths, ProfilePathsDesktopExt as _};
    use crate::state::DocumentWindowState;

    #[derive(Default)]
    struct MockClipboard {
        stored: ClipboardPayload,
    }

    impl OsClipboardBackend for MockClipboard {
        fn read_payload(&mut self) -> Result<ClipboardPayload, NativeIoError> {
            Ok(self.stored.clone())
        }

        fn write_payload(&mut self, payload: &ClipboardPayload) -> Result<(), NativeIoError> {
            self.stored = payload.clone();
            Ok(())
        }
    }

    #[test]
    fn clipboard_bridge_round_trips_rich_text_html_and_rgba_png() {
        let mut src = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let para = src.store_mut().body().index().paragraphs()[0];
        src.execute_command(CommandRequest::new(
            CommandId::new("edit.insertText").unwrap(),
            json!({ "text": "Hello Rich" }),
        ))
        .unwrap();
        src.set_selection(
            DocumentSelection::new(
                StoryScope::Body,
                CaretPosition {
                    part_id: src.package().main_part_id().clone(),
                    paragraph_id: para,
                    utf16_offset: 0,
                },
                CaretPosition {
                    part_id: src.package().main_part_id().clone(),
                    paragraph_id: para,
                    utf16_offset: 10,
                },
            )
            .unwrap(),
        )
        .unwrap();
        src.execute_command(CommandRequest::new(
            CommandId::new("text.bold").unwrap(),
            json!({}),
        ))
        .unwrap();

        let mut os_clip = MockClipboard::default();
        sync_copy_or_cut(&mut src, false, &mut os_clip).unwrap();
        assert_eq!(os_clip.stored.plain_text.as_deref(), Some("Hello Rich"));
        let html = os_clip.stored.word_html.as_deref().unwrap();
        assert!(!extract_html_fragment(html).is_empty());

        let mut dst = EditorSession::new_blank(SessionConfig::default()).unwrap();
        paste_from_backend(&mut dst, PasteMode::KeepSourceFormatting, &mut os_clip).unwrap();
        assert_eq!(dst.snapshot().word_count, 2);

        // Also verify RGBA8 <-> PNG round-trip & image paste injection (`pngBase64`).
        let rgba = vec![
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
        ];
        let png = rgba_image_to_png(2, 2, &rgba).unwrap();
        let (w, h, decoded) = png_to_rgba_image(&png).unwrap();
        assert_eq!((w, h), (2, 2));
        assert_eq!(decoded, rgba);

        let mut img_clip = MockClipboard {
            stored: ClipboardPayload {
                plain_text: None,
                word_html: None,
                ooxml_fragment: None,
                png_bytes: Some(png),
            },
        };
        let mut img_dst = EditorSession::new_blank(SessionConfig::default()).unwrap();
        paste_from_backend(&mut img_dst, PasteMode::KeepSourceFormatting, &mut img_clip).unwrap();
        let has_drawing = img_dst.store_mut().body().index().drawings().len() == 1;
        assert!(has_drawing, "expected pasted PNG to insert drawing node");
    }

    #[test]
    fn clipboard_bridge_enforces_size_and_dimension_limits() {
        let oversized = vec![b'a'; MAX_CLIPBOARD_BYTES + 1];
        let text_too_big = String::from_utf8(oversized).unwrap();
        let mut clip = MockClipboard {
            stored: ClipboardPayload {
                plain_text: Some(text_too_big),
                word_html: None,
                ooxml_fragment: None,
                png_bytes: None,
            },
        };
        let mut dst = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert!(matches!(
            paste_from_backend(&mut dst, PasteMode::KeepTextOnly, &mut clip),
            Err(NativeIoError::PayloadTooLarge(_))
        ));

        let bad_dim = rgba_image_to_png((MAX_IMAGE_DIMENSION_PX + 1) as usize, 1, &[0; 4]);
        assert!(matches!(bad_dim, Err(NativeIoError::InvalidImage(_))));

        let too_big_png = vec![0u8; MAX_CLIPBOARD_IMAGE_BYTES + 1];
        assert!(matches!(
            png_to_rgba_image(&too_big_png),
            Err(NativeIoError::PayloadTooLarge(_))
        ));
    }

    #[test]
    fn file_dialog_filters_cover_docx_dotx_md_pdf_and_default_save_as_for_lossy_call4() {
        let open_filters = file_filters_for_kind(FileDialogKind::Open);
        let open_exts: Vec<&str> = open_filters
            .iter()
            .flat_map(|f| f.extensions.iter().copied())
            .collect();
        for expected in ["docx", "dotx", "md", "markdown", "odt", "pdf"] {
            assert!(open_exts.contains(&expected), "missing Open ext {expected}");
        }
        let cmp_filters = file_filters_for_kind(FileDialogKind::CompareDocx);
        assert_eq!(cmp_filters.len(), 1);
        assert_eq!(cmp_filters[0].extensions, &["docx"]);

        let save_as_filters = file_filters_for_kind(FileDialogKind::SaveAs);
        let save_as_exts: Vec<&str> = save_as_filters
            .iter()
            .flat_map(|f| f.extensions.iter().copied())
            .collect();
        for expected in ["docx", "odt", "md", "markdown", "dotx"] {
            assert!(
                save_as_exts.contains(&expected),
                "missing SaveAs ext {expected}"
            );
        }
        let save_as_md_filters = file_filters_for_kind(FileDialogKind::SaveAsMarkdown);
        assert_eq!(save_as_md_filters[0].extensions, &["md", "markdown"]);

        let profile = ProfilePaths::from_root(PathBuf::from("test-profile"));

        // Lossy PDF import must still default Save As to `.docx`.
        let mut pdf_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        pdf_session.lifecycle_mut().opened_format = FormatId::Pdf;
        pdf_session.lifecycle_mut().lossy_source = true;
        pdf_session.lifecycle_mut().display_name = Some("scan.pdf".to_owned());
        let pdf_target = default_save_target_for_session(&pdf_session, &profile, false);
        assert_eq!(pdf_target.kind, FileDialogKind::SaveAs);
        assert_eq!(pdf_target.file_name, "scan.docx");

        // Native Markdown opened from disk defaults Save As to `.md` with SaveAsMarkdown filter order,
        // while `default_docx_save_target` suggests `.docx`.
        let mut md_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        md_session.lifecycle_mut().opened_format = FormatId::Markdown;
        md_session.lifecycle_mut().lossy_source = false;
        md_session.lifecycle_mut().source_path = Some(PathBuf::from("notes.md"));
        md_session.lifecycle_mut().display_name = Some("notes.md".to_owned());

        let md_target = default_save_target_for_session(&md_session, &profile, false);
        assert_eq!(md_target.kind, FileDialogKind::SaveAsMarkdown);
        assert_eq!(md_target.file_name, "notes.md");

        let docx_fallback = super::default_docx_save_target(&md_session);
        assert_eq!(docx_fallback.kind, FileDialogKind::SaveAs);
        assert_eq!(docx_fallback.file_name, "notes.docx");

        let tpl_target = default_save_target_for_session(&md_session, &profile, true);
        assert_eq!(tpl_target.kind, FileDialogKind::SaveAsTemplate);
        assert_eq!(tpl_target.file_name, "notes.dotx");
        assert_eq!(
            tpl_target.directory.as_deref(),
            Some(profile.locale_templates_dir("en").as_path())
        );
        md_session
            .execute_command(CommandRequest::new(
                CommandId::new("proof.setRunLanguage").unwrap(),
                json!({"scope":"document", "lang":"de-DE"}),
            ))
            .unwrap();
        let target = default_save_target_for_session(&md_session, &profile, true);
        assert_eq!(target.directory, Some(profile.locale_templates_dir("de")));
    }

    #[test]
    fn odt_file_dialog_filters_detection_default_save_as_and_outcome_parsing() {
        let open_filters = file_filters_for_kind(FileDialogKind::Open);
        assert!(
            open_filters
                .iter()
                .any(|f| f.label == "OpenDocument Text" && f.extensions == ["odt"])
        );
        assert!(
            file_filters_for_kind(FileDialogKind::SaveAsMarkdown)
                .iter()
                .any(|f| f.extensions == ["odt"])
        );

        let save_as_odt_filters = file_filters_for_kind(FileDialogKind::SaveAsOdt);
        assert_eq!(save_as_odt_filters[0].extensions, &["odt"]);
        let save_as_odt_exts: Vec<&str> = save_as_odt_filters
            .iter()
            .flat_map(|f| f.extensions.iter().copied())
            .collect();
        for expected in ["odt", "docx", "md", "markdown", "dotx"] {
            assert!(
                save_as_odt_exts.contains(&expected),
                "missing SaveAsOdt ext {expected}"
            );
        }

        let export_odt_filters = file_filters_for_kind(FileDialogKind::ExportOdt);
        assert_eq!(export_odt_filters.len(), 1);
        assert_eq!(export_odt_filters[0].extensions, &["odt"]);

        assert!(super::is_odt_path(std::path::Path::new("report.odt")));
        assert!(super::is_odt_path(std::path::Path::new("REPORT.ODT")));
        assert!(!super::is_odt_path(std::path::Path::new("doc.docx")));
        assert!(!super::is_odt_path(std::path::Path::new("noext")));

        let profile = ProfilePaths::from_root(PathBuf::from("test-profile-odt"));
        let mut odt_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        odt_session.lifecycle_mut().opened_format = FormatId::Odt;
        odt_session.lifecycle_mut().lossy_source = false;
        odt_session.lifecycle_mut().source_path = Some(PathBuf::from("report.odt"));
        odt_session.lifecycle_mut().display_name = Some("report.odt".to_owned());

        let odt_target = default_save_target_for_session(&odt_session, &profile, false);
        assert_eq!(odt_target.kind, FileDialogKind::SaveAsOdt);
        assert_eq!(odt_target.file_name, "report.odt");

        let odt_docx_fallback = super::default_docx_save_target(&odt_session);
        assert_eq!(odt_docx_fallback.kind, FileDialogKind::SaveAs);
        assert_eq!(odt_docx_fallback.file_name, "report.docx");

        let odt_exp = super::default_export_target(&odt_session, "odt");
        assert_eq!(odt_exp.kind, FileDialogKind::ExportOdt);
        assert_eq!(odt_exp.file_name, "report.odt");

        let parsed_odt = super::parse_save_outcome(
            &json!({
                "path": "report.odt",
                "syncedFromMarkdown": false,
                "syncedFromOdt": true,
                "strippedCategories": ["mathEquations"],
            }),
            PathBuf::from("fallback.odt"),
        );
        assert!(parsed_odt.synced_from_odt);
        assert!(!parsed_odt.synced_from_markdown);
        assert_eq!(parsed_odt.stripped_categories, vec!["mathEquations"]);

        let parsed_absent = super::parse_save_outcome(&json!({}), PathBuf::from("fallback.odt"));
        assert!(!parsed_absent.synced_from_odt);
        assert!(!parsed_absent.synced_from_markdown);
    }

    #[test]
    fn native_io_respects_path_sandbox_and_builds_safe_sdi_args() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-nio-{nanos}"));
        let allowed_dir = root.join("allowed");
        let outside_dir = root.join("outside");
        std::fs::create_dir_all(&allowed_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let outside_file = outside_dir.join("secret.docx");
        std::fs::write(&outside_file, b"not-allowed").unwrap();

        let sandbox = PathSandbox::confined(vec![allowed_dir.clone()], vec![allowed_dir.clone()]);
        let session = EditorSession::new_blank(SessionConfig {
            sandbox,
            ..SessionConfig::default()
        })
        .unwrap();
        let profile = ProfilePaths::from_root(root.join("profile"));
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            true,
        );

        assert!(matches!(
            execute_open_file(&mut state, &outside_file),
            Err(NativeIoError::SandboxBlocked(_))
        ));
        assert!(matches!(
            execute_save_as(&mut state, &outside_dir.join("out.docx"), false),
            Err(NativeIoError::SandboxBlocked(_))
        ));

        let spec = SdiLaunchSpec {
            profile_dir: PathBuf::from("C:\\tmp\\prof"),
            open_path: Some(PathBuf::from("--a & b.docx")),
            open_as_copy: None,
            new_from_template: None,
            edit_template: false,
            locale: Some(Locale::En),
            chrome_mode: Some(ChromeMode::ClassicMenus),
            confined: false,
            read_roots: Vec::new(),
            write_roots: Vec::new(),
        };
        let args: Vec<String> = build_sdi_args(&spec)
            .into_iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert!(args.contains(&"--profile-dir".to_owned()));
        assert!(args.contains(&"classic".to_owned()));
        assert!(!args.iter().any(|a| a == "--control"));
        assert!(!args.iter().any(|a| a == "--smoke-exit-ms"));
        assert!(!args.iter().any(|a| a == "--automation-confined"));

        // Verify `--` path guard protects leading `--` filenames through `parse_cli_args`.
        let mut argv = vec!["rocx".to_owned()];
        argv.extend(args);
        let parsed = crate::cli::parse_cli_args(argv).expect("parse SDI args with -- path guard");
        assert_eq!(parsed.open_path, Some(PathBuf::from("--a & b.docx")));

        // Verify confined state propagates sandbox confinement and roots through CLI round-trip.
        let confined_spec = super::sdi_spec_from_state(&state);
        assert!(confined_spec.confined);
        assert_eq!(
            confined_spec.read_roots,
            state.session.sandbox().read_roots()
        );
        assert_eq!(
            confined_spec.write_roots,
            state.session.sandbox().write_roots()
        );
        let mut confined_argv = vec!["rocx".to_owned()];
        confined_argv.extend(
            build_sdi_args(&confined_spec)
                .into_iter()
                .map(|a| a.to_string_lossy().into_owned()),
        );
        let parsed_confined =
            crate::cli::parse_cli_args(confined_argv).expect("parse confined SDI");
        let (rebuilt_sandbox, rebuilt_active) =
            crate::profile::build_startup_sandbox(&parsed_confined).expect("rebuild sandbox");
        assert!(rebuilt_active);
        assert!(rebuilt_sandbox.is_confined());
        assert_eq!(
            rebuilt_sandbox.read_roots(),
            state.session.sandbox().read_roots()
        );
        assert_eq!(
            rebuilt_sandbox.write_roots(),
            state.session.sandbox().write_roots()
        );
        assert!(rebuilt_sandbox.resolve_read_path(&outside_file).is_err());

        // Empty-roots confined sandbox still spawns confined child (never unrestricted).
        let empty_confined_session = EditorSession::new_blank(SessionConfig {
            sandbox: PathSandbox::confined(Vec::new(), Vec::new()),
            ..SessionConfig::default()
        })
        .unwrap();
        let empty_state = DocumentWindowState::from_startup(
            empty_confined_session,
            ProfilePaths::from_root(root.join("profile2")),
            DesktopSettings::default(),
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            true,
        );
        let empty_spec = super::sdi_spec_from_state(&empty_state);
        let mut empty_argv = vec!["rocx".to_owned()];
        empty_argv.extend(
            build_sdi_args(&empty_spec)
                .into_iter()
                .map(|a| a.to_string_lossy().into_owned()),
        );
        let parsed_empty = crate::cli::parse_cli_args(empty_argv).expect("parse empty confined");
        let (rebuilt_empty, empty_active) =
            crate::profile::build_startup_sandbox(&parsed_empty).expect("rebuild empty sandbox");
        assert!(empty_active);
        assert!(rebuilt_empty.is_confined());
        assert!(rebuilt_empty.read_roots().is_empty());
        assert!(rebuilt_empty.write_roots().is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn sdi_open_as_copy_and_execute_open_file_as_copy_leave_doc_untitled() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-nio-copy-{nanos}"));
        let allowed_dir = root.join("allowed");
        std::fs::create_dir_all(&allowed_dir).unwrap();

        let copy_spec = SdiLaunchSpec {
            profile_dir: PathBuf::from("C:\\tmp\\prof"),
            open_path: None,
            open_as_copy: Some(PathBuf::from("Copy Source.docx")),
            new_from_template: None,
            edit_template: false,
            locale: Some(Locale::En),
            chrome_mode: Some(ChromeMode::ModernRibbon),
            confined: false,
            read_roots: Vec::new(),
            write_roots: Vec::new(),
        };
        let mut copy_argv = vec!["rocx".to_owned()];
        copy_argv.extend(
            build_sdi_args(&copy_spec)
                .into_iter()
                .map(|a| a.to_string_lossy().into_owned()),
        );
        let parsed_copy = crate::cli::parse_cli_args(copy_argv).expect("parse copy SDI args");
        assert_eq!(
            parsed_copy.open_as_copy,
            Some(PathBuf::from("Copy Source.docx"))
        );

        let sandbox = PathSandbox::confined(vec![allowed_dir.clone()], vec![allowed_dir.clone()]);
        let session = EditorSession::new_blank(SessionConfig {
            sandbox,
            ..SessionConfig::default()
        })
        .unwrap();
        let profile = ProfilePaths::from_root(root.join("profile"));
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            DesktopSettings::default(),
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            true,
        );

        let allowed_file = allowed_dir.join("copy_source.docx");
        std::fs::write(
            &allowed_file,
            rocx_store::OoxmlPackage::new_blank().to_bytes().unwrap(),
        )
        .unwrap();
        let before_recents = state.settings.recent_files.clone();
        super::execute_open_file_as_copy(&mut state, &allowed_file).expect("open as copy");
        assert_eq!(state.session.lifecycle().source_path, None);
        assert_eq!(state.session.lifecycle().display_name, None);
        assert!(state.session.requires_save_as());
        assert_eq!(state.settings.recent_files, before_recents);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn optional_clipboard_error_treats_missing_html_unknown_and_conversion_as_absent_while_propagating_occupied()
     {
        assert!(super::map_optional_clipboard_error(arboard::Error::ContentNotAvailable).is_ok());
        assert!(super::map_optional_clipboard_error(arboard::Error::ConversionFailure).is_ok());
        assert!(
            super::map_optional_clipboard_error(arboard::Error::Unknown {
                description: "failed to read clipboard string".to_owned(),
            })
            .is_ok()
        );
        assert!(matches!(
            super::map_optional_clipboard_error(arboard::Error::ClipboardNotSupported),
            Err(NativeIoError::ClipboardUnavailable(_))
        ));
        assert!(matches!(
            super::map_optional_clipboard_error(arboard::Error::ClipboardOccupied),
            Err(NativeIoError::ClipboardUnavailable(_))
        ));
    }

    #[test]
    fn os_clipboard_matching_rejects_empty_and_mismatched_images_while_matching_reencoded_png() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let png_a = rgba_image_to_png(1, 1, &[255, 0, 0, 255]).unwrap();
        let png_b = rgba_image_to_png(1, 1, &[0, 255, 0, 255]).unwrap();

        session.set_last_clipboard(Some(ClipboardPayload {
            plain_text: None,
            word_html: Some(
                "<!--StartFragment--><img src=\"img.png\"><!--EndFragment-->".to_owned(),
            ),
            ooxml_fragment: Some("<pkg:package/>".to_owned()),
            png_bytes: Some(png_a.clone()),
        }));

        // Empty OS clipboard must never match or paste stale `session.last_clipboard()`.
        let mut empty_clip = MockClipboard::default();
        assert!(!super::os_matches_session_clipboard(
            &ClipboardPayload::default(),
            session.last_clipboard()
        ));
        let empty_outcome = paste_from_backend(
            &mut session,
            PasteMode::KeepSourceFormatting,
            &mut empty_clip,
        )
        .unwrap();
        assert!(!empty_outcome.changed);
        assert!(session.store_mut().body().index().drawings().is_empty());

        // Same image pixels with word_html=None on OS side matches & preserves ooxmlFragment.
        let (w, h, rgba) = png_to_rgba_image(&png_a).unwrap();
        let reencoded_png = rgba_image_to_png(w, h, &rgba).unwrap();
        let mut same_img_clip = MockClipboard {
            stored: ClipboardPayload {
                plain_text: None,
                word_html: None,
                ooxml_fragment: None,
                png_bytes: Some(reencoded_png),
            },
        };
        let same_req = super::prepare_paste_command(
            &session,
            PasteMode::KeepSourceFormatting,
            CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({})),
            &mut same_img_clip,
        )
        .unwrap();
        assert!(same_req.params.get("pngBase64").is_none());

        // Different OS image bytes must inject new pngBase64 rather than pasting stale internal image.
        let mut other_img_clip = MockClipboard {
            stored: ClipboardPayload {
                plain_text: None,
                word_html: None,
                ooxml_fragment: None,
                png_bytes: Some(png_b),
            },
        };
        let diff_req = super::prepare_paste_command(
            &session,
            PasteMode::KeepSourceFormatting,
            CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({})),
            &mut other_img_clip,
        )
        .unwrap();
        assert!(diff_req.params["pngBase64"].as_str().is_some());

        // External app adding PNG alongside unchanged text must NOT falsely match session text copy.
        session.set_last_clipboard(Some(ClipboardPayload {
            plain_text: Some("Same text".to_owned()),
            word_html: None,
            ooxml_fragment: Some("<pkg:package/>".to_owned()),
            png_bytes: None,
        }));
        let mut ext_png_clip = MockClipboard {
            stored: ClipboardPayload {
                plain_text: Some("Same text".to_owned()),
                word_html: None,
                ooxml_fragment: None,
                png_bytes: Some(png_a),
            },
        };
        assert!(!super::os_matches_session_clipboard(
            &ext_png_clip.stored,
            session.last_clipboard()
        ));
        let ext_png_req = super::prepare_paste_command(
            &session,
            PasteMode::KeepSourceFormatting,
            CommandRequest::new(CommandId::new("edit.paste").unwrap(), json!({})),
            &mut ext_png_clip,
        )
        .unwrap();
        assert!(ext_png_req.params["pngBase64"].as_str().is_some());

        // Huge raw clipboard text with CRLF exceeding MAX_CLIPBOARD_BYTES must be rejected pre-normalize.
        let crlf_pairs = MAX_CLIPBOARD_BYTES / 2 + 1;
        let huge_crlf = "\r\n".repeat(crlf_pairs);
        assert!(huge_crlf.len() > MAX_CLIPBOARD_BYTES);
        assert!(matches!(
            super::normalize_bounded_clipboard_text(huge_crlf),
            Err(NativeIoError::PayloadTooLarge(_))
        ));
        assert_eq!(
            super::normalize_bounded_clipboard_text("a\r\nb\rc".to_owned()).unwrap(),
            Some("a\nb\nc".to_owned())
        );
    }

    #[test]
    fn execute_open_file_opens_dotx_with_edit_template_bound_to_path() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-open-dotx-{nanos}"));
        let profile = ProfilePaths::from_root(root.join("profile"));
        let settings = profile.ensure_initialized().unwrap();
        let tpl_path = root.join("Custom.dotx");

        let mut writer = EditorSession::new_blank(SessionConfig::default()).unwrap();
        writer
            .execute_command(CommandRequest::new(
                CommandId::new("file.saveAs").unwrap(),
                json!({ "path": tpl_path.to_string_lossy(), "format": "dotx" }),
            ))
            .unwrap();

        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        execute_open_file(&mut state, &tpl_path).unwrap();
        assert_eq!(state.session.lifecycle().opened_format, FormatId::Dotx);
        assert_eq!(
            state.session.lifecycle().source_path.as_deref(),
            Some(tpl_path.as_path())
        );
        assert!(!state.session.requires_save_as());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn png_codecs_html_fragment_markdown_detection_and_save_targets() {
        assert!(matches!(
            rgba_image_to_png(0, 1, &[]),
            Err(NativeIoError::InvalidImage(_))
        ));
        assert!(matches!(
            rgba_image_to_png(2, 2, &[0, 0, 0, 255]),
            Err(NativeIoError::InvalidImage(_))
        ));
        assert!(matches!(
            png_to_rgba_image(&[]),
            Err(NativeIoError::PayloadTooLarge(_))
        ));
        assert!(matches!(
            png_to_rgba_image(b"not-a-png"),
            Err(NativeIoError::InvalidImage(_))
        ));

        assert_eq!(
            extract_html_fragment("<html><!--StartFragment--><b>Hi</b><!--EndFragment--></html>"),
            "<b>Hi</b>"
        );
        assert_eq!(
            extract_html_fragment("<!--StartFragment--><i>Open"),
            "<i>Open"
        );
        assert_eq!(extract_html_fragment("  <p>Plain</p> "), "<p>Plain</p>");

        assert!(super::is_markdown_path(std::path::Path::new("notes.md")));
        assert!(super::is_markdown_path(std::path::Path::new(
            "README.MARKDOWN"
        )));
        assert!(!super::is_markdown_path(std::path::Path::new("doc.docx")));
        assert!(!super::is_markdown_path(std::path::Path::new("noext")));

        let _ = super::image_mime_for_path(std::path::Path::new("scan.tiff")).unwrap();
        let _ = super::image_mime_for_path(std::path::Path::new("SCAN.TIF")).unwrap();
        assert_eq!(
            super::image_mime_for_path(std::path::Path::new("photo.jxl")).unwrap(),
            "image/jxl"
        );
        assert_eq!(
            super::image_mime_for_path(std::path::Path::new("PHOTO.JXL")).unwrap(),
            "image/jxl"
        );
        assert!(super::image_mime_for_path(std::path::Path::new("bad.exe")).is_err());

        for kind in [
            FileDialogKind::Open,
            FileDialogKind::SaveAs,
            FileDialogKind::SaveAsMarkdown,
            FileDialogKind::SaveAsOdt,
            FileDialogKind::SaveAsFodt,
            FileDialogKind::SaveAsHwpx,
            FileDialogKind::SaveAsTemplate,
            FileDialogKind::NewFromTemplate,
            FileDialogKind::ExportMarkdown,
            FileDialogKind::ExportOdt,
            FileDialogKind::ExportFodt,
            FileDialogKind::ExportHwpx,
            FileDialogKind::ExportPdf,
            FileDialogKind::InsertImage,
            FileDialogKind::ReplaceImage,
            FileDialogKind::WatermarkImage,
            FileDialogKind::ImportStyles,
            FileDialogKind::CompareDocx,
            FileDialogKind::Concordance,
            FileDialogKind::MailMergeData,
            FileDialogKind::MasterSubDoc,
            FileDialogKind::MasterTemplate,
            FileDialogKind::OleAttachment,
            FileDialogKind::EmbeddedMedia,
            FileDialogKind::MediaPoster,
            FileDialogKind::ExtractMedia,
        ] {
            assert!(!file_filters_for_kind(kind).is_empty());
        }

        let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let profile = ProfilePaths::from_root(std::env::temp_dir().join("rocx-native-targets"));
        let docx_t = super::default_docx_save_target(&s);
        assert!(docx_t.file_name.ends_with(".docx"));
        let tpl_t = default_save_target_for_session(&s, &profile, true);
        assert!(tpl_t.file_name.ends_with(".dotx"));
        let md_exp = super::default_export_target(&s, "md");
        assert_eq!(md_exp.kind, FileDialogKind::ExportMarkdown);
        let pdf_exp = super::default_export_target(&s, "pdf");
        assert_eq!(pdf_exp.kind, FileDialogKind::ExportPdf);
    }

    #[test]
    fn fodt_path_detection_and_export_targets() {
        assert!(super::is_fodt_path(std::path::Path::new("flat.fodt")));
        assert!(super::is_fodt_path(std::path::Path::new("FLAT.FODT")));
        assert!(!super::is_fodt_path(std::path::Path::new("doc.odt")));

        let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let fodt_exp = super::default_export_target(&s, "fodt");
        assert_eq!(fodt_exp.kind, FileDialogKind::ExportFodt);
        assert!(fodt_exp.file_name.ends_with(".fodt"));
        assert!(!file_filters_for_kind(FileDialogKind::SaveAsFodt).is_empty());
        assert!(!file_filters_for_kind(FileDialogKind::ExportFodt).is_empty());
    }

    #[test]
    fn hwpx_path_detection_and_export_targets() {
        assert!(super::is_hwpx_path(std::path::Path::new("report.hwpx")));
        assert!(super::is_hwpx_path(std::path::Path::new("REPORT.HWPX")));
        assert!(!super::is_hwpx_path(std::path::Path::new("doc.docx")));

        let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let hwpx_exp = super::default_export_target(&s, "hwpx");
        assert_eq!(hwpx_exp.kind, FileDialogKind::ExportHwpx);
        assert!(hwpx_exp.file_name.ends_with(".hwpx"));
        assert!(!file_filters_for_kind(FileDialogKind::SaveAsHwpx).is_empty());
        assert!(!file_filters_for_kind(FileDialogKind::ExportHwpx).is_empty());
    }

    #[test]
    fn m20_open_and_export_filters_cover_rtf_txt_html_epub_merge_and_redact() {
        for kind in [
            FileDialogKind::ExportRedactedPdf,
            FileDialogKind::ExportRtf,
            FileDialogKind::ExportTxt,
            FileDialogKind::ExportHtml,
            FileDialogKind::ExportEpub,
            FileDialogKind::MergeDocx,
        ] {
            assert!(!file_filters_for_kind(kind).is_empty());
        }

        let open_exts: Vec<&str> = file_filters_for_kind(FileDialogKind::Open)
            .iter()
            .flat_map(|spec| spec.extensions.iter().copied())
            .collect();
        for ext in ["hwpx", "rtf", "txt", "html", "htm", "epub"] {
            assert!(open_exts.contains(&ext), "open filters missing .{ext}");
        }

        let s = EditorSession::new_blank(SessionConfig::default()).unwrap();
        assert_eq!(
            super::default_export_target(&s, "rtf").kind,
            FileDialogKind::ExportRtf
        );
        assert_eq!(
            super::default_export_target(&s, "txt").kind,
            FileDialogKind::ExportTxt
        );
        assert_eq!(
            super::default_export_target(&s, "html").kind,
            FileDialogKind::ExportHtml
        );
        assert_eq!(
            super::default_export_target(&s, "epub").kind,
            FileDialogKind::ExportEpub
        );
        assert_eq!(
            file_filters_for_kind(FileDialogKind::ExportRedactedPdf)[0].extensions,
            &["pdf"]
        );
        assert_eq!(
            file_filters_for_kind(FileDialogKind::MergeDocx)[0].extensions,
            &["docx"]
        );
    }

    #[test]
    fn native_io_file_workflows_markdown_roundtrip_export_images_styles_and_templates() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-native-wf-{nanos}"));
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let profile = ProfilePaths::from_root(root.join("profile"));
        let settings = profile.ensure_initialized().unwrap();
        let tpl_dir = profile.templates_dir();

        let sandbox = PathSandbox::confined(
            vec![work.clone(), tpl_dir.clone()],
            vec![work.clone(), tpl_dir.clone()],
        );
        let session = EditorSession::new_blank(SessionConfig {
            sandbox,
            ..SessionConfig::default()
        })
        .unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        let templates = scan_personal_templates(&state.profile, state.session.sandbox());
        assert!(!templates.is_empty());

        execute_new_blank_document(&mut state).unwrap();
        let normal_tpl = tpl_dir.join("Normal.dotx");
        if normal_tpl.exists() {
            execute_new_from_template(&mut state, &normal_tpl).unwrap();
            execute_import_styles(&mut state, &normal_tpl).unwrap();
        }

        // Insert styled content -> SaveAs Markdown returns stripped categories, Save direct syncs cleanly.
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Hello markdown" }),
            ))
            .unwrap();
        let md_path = work.join("notes.md");
        let md_out = execute_save_as_detailed(&mut state, &md_path, false).unwrap();
        assert_eq!(
            std::fs::canonicalize(&md_out.path).unwrap(),
            std::fs::canonicalize(&md_path).unwrap()
        );
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.selectAll").unwrap(),
                json!({}),
            ))
            .unwrap();
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("text.underline").unwrap(),
                json!({ "value": "single" }),
            ))
            .unwrap();
        let direct_md = execute_save_direct_detailed(&mut state).unwrap();
        assert!(direct_md.synced_from_markdown);
        assert!(!direct_md.stripped_categories.is_empty());

        let md_target = default_save_target_for_session(&state.session, &state.profile, false);
        assert_eq!(md_target.kind, FileDialogKind::SaveAsMarkdown);
        assert!(md_target.file_name.ends_with(".md"));

        let odt_path = work.join("notes.odt");
        let odt_out = execute_save_as_detailed(&mut state, &odt_path, false).unwrap();
        assert_eq!(
            std::fs::canonicalize(&odt_out.path).unwrap(),
            std::fs::canonicalize(&odt_path).unwrap()
        );
        assert!(!odt_out.synced_from_odt);
        let odt_target = default_save_target_for_session(&state.session, &state.profile, false);
        assert_eq!(odt_target.kind, FileDialogKind::SaveAsOdt);
        assert!(odt_target.file_name.ends_with(".odt"));

        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.equation").unwrap(),
                json!({ "linearText": "x+y=z" }),
            ))
            .unwrap();
        let direct_odt = execute_save_direct_detailed(&mut state).unwrap();
        assert!(direct_odt.synced_from_odt);
        assert!(!direct_odt.synced_from_markdown);
        assert!(
            direct_odt
                .stripped_categories
                .contains(&"mathEquations".to_owned())
        );

        let docx_path = work.join("doc.docx");
        assert_eq!(
            std::fs::canonicalize(execute_save_as(&mut state, &docx_path, false).unwrap()).unwrap(),
            std::fs::canonicalize(&docx_path).unwrap()
        );
        assert_eq!(
            std::fs::canonicalize(execute_save_direct(&mut state).unwrap()).unwrap(),
            std::fs::canonicalize(&docx_path).unwrap()
        );

        let exp_pdf = work.join("out.pdf");
        assert_eq!(
            std::fs::canonicalize(execute_export(&mut state, &exp_pdf, "pdf").unwrap()).unwrap(),
            std::fs::canonicalize(&exp_pdf).unwrap()
        );
        let exp_md = work.join("out.md");
        assert_eq!(
            std::fs::canonicalize(execute_export(&mut state, &exp_md, "md").unwrap()).unwrap(),
            std::fs::canonicalize(&exp_md).unwrap()
        );
        let exp_odt = work.join("out.odt");
        assert_eq!(
            std::fs::canonicalize(execute_export(&mut state, &exp_odt, "odt").unwrap()).unwrap(),
            std::fs::canonicalize(&exp_odt).unwrap()
        );

        let img_bytes = rgba_image_to_png(1, 1, &[255, 0, 0, 255]).unwrap();
        let png_path = work.join("pixel.png");
        std::fs::write(&png_path, img_bytes).unwrap();
        execute_insert_image(&mut state, &png_path).unwrap();

        let replace_rgba = [0u8, 255, 0, 255].repeat(8);
        let replacement_bytes = rgba_image_to_png(4, 2, &replace_rgba).unwrap();
        let replace_path = work.join("replace.png");
        std::fs::write(&replace_path, &replacement_bytes).unwrap();
        execute_replace_image(&mut state, &replace_path, false).unwrap();
        assert!(
            state
                .session
                .package()
                .raw_parts()
                .values()
                .any(|b| b == &replacement_bytes)
        );

        let bad_img_path = work.join("bad.xyz");
        std::fs::write(&bad_img_path, b"x").unwrap();
        assert!(matches!(
            execute_insert_image(&mut state, &bad_img_path),
            Err(NativeIoError::InvalidImage(_))
        ));
        assert!(matches!(
            execute_replace_image(&mut state, &bad_img_path, true),
            Err(NativeIoError::InvalidImage(_))
        ));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn native_io_apply_concordance_enforces_sandbox_and_marks_entries() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-native-conc-{nanos}"));
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let profile = ProfilePaths::from_root(root.join("profile"));
        let settings = profile.ensure_initialized().unwrap();

        let sandbox = PathSandbox::confined(vec![work.clone()], vec![work.clone()]);
        let session = EditorSession::new_blank(SessionConfig {
            sandbox,
            ..SessionConfig::default()
        })
        .unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Widget here." }),
            ))
            .unwrap();

        let conc_ok = work.join("index_terms.tsv");
        std::fs::write(&conc_ok, "Widget\tComponents:Widget\n").unwrap();
        let conc_outside = root.join("outside.tsv");
        std::fs::write(&conc_outside, "Widget\tOutside\n").unwrap();

        assert!(matches!(
            super::execute_apply_concordance(&mut state, &conc_outside),
            Err(super::NativeIoError::SandboxBlocked(_))
        ));
        assert!(matches!(
            super::execute_apply_concordance(
                &mut state,
                std::path::Path::new(r"\\server\share\evil.tsv")
            ),
            Err(super::NativeIoError::SandboxBlocked(_))
        ));
        super::execute_apply_concordance(&mut state, &conc_ok).unwrap();
        let xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(state.session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(xml.contains("Components:Widget"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn failed_sandboxed_open_preserves_active_document_and_clears_on_retry_success() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-native-sb-retry-{nanos}"));
        std::fs::create_dir_all(&root).unwrap();
        let profile = ProfilePaths::from_root(root.join("profile"));
        let settings = profile.ensure_initialized().unwrap();

        let bad_loader = std::sync::Arc::new(
            rocx_sandbox::SandboxedDocumentLoader::with_worker_exe(root.join("missing-worker.exe")),
        );
        let failing_session = EditorSession::new_blank(SessionConfig {
            sandbox_loader: Some(bad_loader),
            ..SessionConfig::default()
        })
        .unwrap();
        let mut state = DocumentWindowState::from_startup(
            failing_session,
            profile.clone(),
            settings.clone(),
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Keep me intact." }),
            ))
            .unwrap();

        let target_doc = root.join("sample.docx");
        std::fs::write(
            &target_doc,
            rocx_store::embedded_default_normal_dotx()
                .to_bytes()
                .unwrap(),
        )
        .unwrap();

        let err = super::execute_open_file(&mut state, &target_doc).unwrap_err();
        assert!(matches!(err, super::NativeIoError::SandboxLoadFailed(_)));
        let pending = state
            .pending_sandbox_retry
            .clone()
            .expect("pending retry must be recorded");
        assert_eq!(
            pending.kind,
            rocx_sandbox::SandboxFailureKind::SandboxUnavailable
        );
        assert_eq!(pending.last_tier, rocx_sandbox::RetryTier::Standard);
        assert!(!pending.skip_embedded_media);
        assert!(!state.dismissed_banners.sandbox_load_failed);
        let intact_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(state.session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(intact_xml.contains("Keep me intact."));

        let mut ok_state = DocumentWindowState::from_startup(
            EditorSession::new_blank(SessionConfig::default()).unwrap(),
            profile,
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        ok_state.pending_sandbox_retry = Some(pending);
        ok_state.dismissed_banners.sandbox_load_failed = true;
        super::execute_open_file_with_retry(
            &mut ok_state,
            &target_doc,
            rocx_sandbox::RetryTier::Elevated,
            true,
        )
        .expect("retry open with working loader succeeds");
        assert!(ok_state.pending_sandbox_retry.is_none());
        assert!(!ok_state.dismissed_banners.sandbox_load_failed);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn issue11_execute_batch_export_writes_selected_formats_and_validates_inputs() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-issue11-batch-export-{nanos}"));
        let out_dir = root.join("exports");
        std::fs::create_dir_all(&out_dir).unwrap();

        let profile = ProfilePaths::from_root(root.join("profile"));
        let settings = profile.ensure_initialized().unwrap();
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );
        state
            .session
            .execute_command(CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "Batch export smoke test" }),
            ))
            .unwrap();

        assert!(super::execute_batch_export(&mut state, &out_dir, &[]).is_err());
        assert!(
            super::execute_batch_export(&mut state, &root.join("missing-dir"), &["pdf"]).is_err()
        );

        let report = super::execute_batch_export(&mut state, &out_dir, &["md", "txt", "pdf"])
            .expect("batch export should succeed");
        assert!(report.errors.is_empty(), "errors: {:?}", report.errors);
        assert_eq!(report.written.len(), 3);
        for written in &report.written {
            assert!(
                written.is_file(),
                "missing exported file {}",
                written.display()
            );
        }
        assert!(out_dir.join("Untitled.md").is_file());
        assert!(out_dir.join("Untitled.txt").is_file());
        assert!(out_dir.join("Untitled.pdf").is_file());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn native_io_insert_jxl_image_succeeds_within_sandbox() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-native-jxl-{nanos}"));
        let work = root.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let profile = ProfilePaths::from_root(root.join("profile"));
        let settings = profile.ensure_initialized().unwrap();
        let sandbox = PathSandbox::confined(vec![work.clone()], vec![work.clone()]);
        let session = EditorSession::new_blank(SessionConfig {
            sandbox,
            ..SessionConfig::default()
        })
        .unwrap();
        let mut state = DocumentWindowState::from_startup(
            session,
            profile,
            settings,
            rocx_store::TemplateUpdateOutcome::NoAttachedTemplate,
            false,
        );

        let png_bytes = rgba_image_to_png(4, 4, &[12, 180, 240, 255].repeat(16)).unwrap();
        let jxl_bytes = rocx_paint_ir::compress_raster_image(
            &png_bytes,
            &rocx_paint_ir::ImageCompressionOptions {
                target_ppi: None,
                format: rocx_contracts::ImageCompressionFormat::Jxl,
                jxl_quality: Some(90),
                ..rocx_paint_ir::ImageCompressionOptions::default()
            },
        )
        .unwrap()
        .bytes;
        let jxl_path = work.join("sample.jxl");
        std::fs::write(&jxl_path, &jxl_bytes).unwrap();
        execute_insert_image(&mut state, &jxl_path).unwrap();
        assert!(
            state
                .session
                .package()
                .raw_parts()
                .keys()
                .any(|id| id.as_str().ends_with(".jxl"))
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_master_subdoc_target_handles_relative_and_missing_paths() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-master-subdoc-{nanos}"));
        let nested_dir = root.join("chapters").join("part1");
        std::fs::create_dir_all(&nested_dir).unwrap();

        let master_path = root.join("book.docx");
        let ch1_path = root.join("ch1.docx");
        let ch2_path = nested_dir.join("ch2.docx");
        std::fs::write(&master_path, b"master").unwrap();
        std::fs::write(&ch1_path, b"ch1").unwrap();
        std::fs::write(&ch2_path, b"ch2").unwrap();

        // Direct relative sibling path
        let resolved_ch1 =
            super::resolve_master_subdoc_target(Some(master_path.as_path()), "ch1.docx")
                .expect("sibling relative subdoc should resolve");
        assert_eq!(resolved_ch1, ch1_path);

        // Nested relative path with mixed separators
        let resolved_ch2 = super::resolve_master_subdoc_target(
            Some(master_path.as_path()),
            "chapters/part1\\ch2.docx",
        )
        .expect("nested relative subdoc should resolve");
        assert_eq!(resolved_ch2, ch2_path);

        // Absolute path
        let abs_str = ch2_path.to_string_lossy().into_owned();
        let resolved_abs = super::resolve_master_subdoc_target(None, &abs_str)
            .expect("absolute path should resolve without master_source");
        assert_eq!(resolved_abs, ch2_path);

        // file:// URI
        let file_uri_path = ch1_path.to_string_lossy().replace('\\', "/");
        let file_uri = if file_uri_path.starts_with('/') {
            format!("file://{file_uri_path}")
        } else {
            format!("file:///{file_uri_path}")
        };
        let resolved_uri = super::resolve_master_subdoc_target(None, &file_uri)
            .expect("file:// URI subdoc should resolve");
        assert_eq!(resolved_uri, ch1_path);

        // Missing file returns descriptive error
        let missing_err =
            super::resolve_master_subdoc_target(Some(master_path.as_path()), "missing.docx")
                .unwrap_err();
        assert!(
            missing_err.contains("missing.docx")
                || missing_err.to_lowercase().contains("not found"),
            "unexpected missing file error: {missing_err}"
        );

        // Unsaved master (None) with relative path returns descriptive error
        let unsaved_err =
            super::resolve_master_subdoc_target(None, "chapters/part1/ch2.docx").unwrap_err();
        assert!(
            unsaved_err.to_lowercase().contains("saved")
                || unsaved_err.to_lowercase().contains("relative"),
            "unexpected unsaved master error: {unsaved_err}"
        );

        // Empty path returns descriptive error
        assert!(super::resolve_master_subdoc_target(Some(master_path.as_path()), "   ").is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn resolve_master_subdoc_target_decodes_percent_escapes_parent_dirs_and_rejects_unsafe_uris() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-master-uri-{nanos}"));
        let vol_dir = root.join("vol1");
        let shared_dir = root.join("shared docs");
        std::fs::create_dir_all(&vol_dir).unwrap();
        std::fs::create_dir_all(&shared_dir).unwrap();

        let master_path = vol_dir.join("book.docx");
        let chapter_space = vol_dir.join("Chapter 1.docx");
        let shared_chapter = shared_dir.join("Appendix A.docx");
        std::fs::write(&master_path, b"master").unwrap();
        std::fs::write(&chapter_space, b"ch1").unwrap();
        std::fs::write(&shared_chapter, b"app").unwrap();

        let resolved_pct = super::resolve_master_subdoc_target(
            Some(master_path.as_path()),
            "Chapter%201.docx",
        )
        .expect("%20 relative target should resolve");
        assert_eq!(resolved_pct, chapter_space);

        let resolved_parent = super::resolve_master_subdoc_target(
            Some(master_path.as_path()),
            "../shared%20docs/Appendix%20A.docx",
        )
        .expect("../ + %20 relative target should resolve");
        assert_eq!(resolved_parent, shared_chapter);

        let disp = super::display_path_for_master_subdoc(
            Some(master_path.as_path()),
            "../shared%20docs/Appendix%20A.docx",
        );
        assert_eq!(disp, shared_chapter);

        let encoded_uri_path = chapter_space
            .to_string_lossy()
            .replace('\\', "/")
            .replace(' ', "%20");
        let file_uri = if encoded_uri_path.starts_with('/') {
            format!("file://{encoded_uri_path}")
        } else {
            format!("file:///{encoded_uri_path}")
        };
        let resolved_uri = super::resolve_master_subdoc_target(None, &file_uri)
            .expect("file:/// URI with %20 should resolve");
        assert_eq!(resolved_uri, chapter_space);

        assert!(
            super::resolve_master_subdoc_target(
                Some(master_path.as_path()),
                "https://example.com/ch1.docx",
            )
            .is_err()
        );
        assert!(
            super::resolve_master_subdoc_target(
                Some(master_path.as_path()),
                r"\\server\share\ch1.docx",
            )
            .is_err()
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn template_save_prepares_only_an_allowed_language_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let profile = ProfilePaths::from_root(tmp.path().to_owned());
        let target = profile.locale_templates_dir("de-DE");
        let denied = PathSandbox::confined(vec![tmp.path().into()], vec![]);
        assert!(!super::prepare_template_directory(
            &profile, &denied, &target
        ));
        assert!(!target.exists());
        let unrestricted = PathSandbox::unrestricted();
        assert!(super::prepare_template_directory(
            &profile,
            &unrestricted,
            &target
        ));
        assert!(target.is_dir());
        assert!(!super::prepare_template_directory(
            &profile, &denied, &target
        ));
        let outside = tmp.path().join("other");
        assert!(!super::prepare_template_directory(
            &profile,
            &unrestricted,
            &outside
        ));
        assert!(!outside.exists());
    }

    #[test]
    fn scan_personal_templates_filters_by_active_language_subfolder() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-scan-lang-{nanos}"));
        let profile = ProfilePaths::from_root(root.join("profile"));
        profile.ensure_initialized().expect("init profile");

        let dotx_bytes = rocx_store::embedded_default_normal_dotx()
            .to_bytes()
            .expect("dotx bytes");
        let en_custom = profile.locale_templates_dir("en-US").join("USMemo.dotx");
        let en_gb_custom = profile.locale_templates_dir("en-GB").join("UKReport.dotx");
        let de_custom = profile.locale_templates_dir("de-DE").join("Brief.dotx");
        let fr_custom = profile.locale_templates_dir("fr").join("Rapport.dotx");
        std::fs::write(&en_custom, &dotx_bytes).unwrap();
        std::fs::write(&en_gb_custom, &dotx_bytes).unwrap();
        std::fs::write(&de_custom, &dotx_bytes).unwrap();
        std::fs::write(&fr_custom, &dotx_bytes).unwrap();

        let sandbox = PathSandbox::unrestricted();

        let en_us_found = super::scan_personal_templates_for_language(&profile, &sandbox, "en-US");
        assert!(en_us_found.contains(&profile.locale_normal_template_path("en-US")));
        assert!(en_us_found.contains(&en_custom));
        assert!(!en_us_found.contains(&en_gb_custom));
        assert!(!en_us_found.contains(&de_custom));
        assert!(!en_us_found.contains(&fr_custom));

        let en_gb_found = super::scan_personal_templates_for_language(&profile, &sandbox, "en-GB");
        assert!(en_gb_found.contains(&profile.locale_normal_template_path("en-GB")));
        assert!(en_gb_found.contains(&en_gb_custom));
        assert!(!en_gb_found.contains(&en_custom));
        assert!(!en_gb_found.contains(&de_custom));

        let de_found = super::scan_personal_templates_for_language(&profile, &sandbox, "de-DE");
        assert!(de_found.contains(&profile.locale_normal_template_path("de")));
        assert!(de_found.contains(&de_custom));
        assert!(!de_found.contains(&en_custom));
        assert!(!de_found.contains(&fr_custom));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn open_folder_in_file_manager_rejects_missing_or_file_path() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("rocx-open-folder-{nanos}"));
        std::fs::create_dir_all(&root).expect("mkdir root");

        let missing = root.join("missing");
        assert!(super::open_folder_in_file_manager(&missing).is_err());

        let regular_file = root.join("app.log");
        std::fs::write(&regular_file, b"log line").expect("write file");
        assert!(super::open_folder_in_file_manager(&regular_file).is_err());

        let link_target = root.join("real_dir");
        std::fs::create_dir_all(&link_target).expect("mkdir target");
        let link_path = root.join("sym_dir");
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link_path)
                .arg(&link_target)
                .status()
                .expect("mklink /J");
            assert!(status.success());
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&link_target, &link_path).expect("symlink dir");
        }
        #[cfg(any(windows, unix))]
        assert!(matches!(
            super::open_folder_in_file_manager(&link_path),
            Err(super::NativeIoError::SandboxBlocked(_))
        ));

        let cmd = super::build_open_folder_command(&link_target);
        let args: Vec<_> = cmd.get_args().collect();
        assert_eq!(args, vec![link_target.as_os_str()]);

        let _ = std::fs::remove_dir_all(&root);
    }
}
