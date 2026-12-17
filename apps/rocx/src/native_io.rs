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
mod tests;
