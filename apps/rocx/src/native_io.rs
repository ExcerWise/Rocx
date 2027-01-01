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
    ExportCompliancePack,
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
    label: "Mail Merge Data Sources (CSV, TSV, JSON, Excel)",
    extensions: &["csv", "tsv", "json", "xlsx", "txt"],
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
    pub workspace: Option<PathBuf>,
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
    #[error("failed to launch new window: {0}")]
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

mod save_target_session;
pub(crate) use self::save_target_session::prepare_template_directory;
use self::save_target_session::{
    current_doc_stem, read_bounded_clipboard_html, read_bounded_clipboard_image,
    read_bounded_clipboard_text, validate_clipboard_payload_bounds,
};
pub use self::save_target_session::{
    default_docx_save_target, default_export_target, default_save_target_for_session,
    extract_html_fragment, file_filters_for_kind, is_fodt_path, is_hwpx_path, is_markdown_path,
    is_odt_path, paste_from_backend, png_to_rgba_image, prepare_paste_command,
    push_session_clipboard_to_backend, rgba_image_to_png, scan_personal_templates,
    scan_personal_templates_for_language, sync_copy_or_cut,
};
#[cfg(test)]
use self::save_target_session::{
    map_optional_clipboard_error, normalize_bounded_clipboard_text, os_matches_session_clipboard,
};

mod execute;
#[cfg(test)]
pub(crate) use self::execute::build_open_folder_command;
pub(crate) use self::execute::{
    batch_export_targets, confined_templates_dir, confined_templates_dir_for_language,
    display_path_for_master_subdoc, execute_batch_export_approved, open_folder_in_file_manager,
    resolve_master_subdoc_target,
};
pub use self::execute::{
    build_async_file_dialog, build_sdi_args, build_sdi_command, default_batch_export_dir,
    execute_apply_concordance, execute_batch_export, execute_export, execute_import_styles,
    execute_insert_image, execute_new_blank_document, execute_new_from_template, execute_open_file,
    execute_open_file_as_copy, execute_open_file_with_retry, execute_replace_image,
    execute_save_as, execute_save_as_detailed, execute_save_direct, execute_save_direct_detailed,
    sdi_spec_from_state, spawn_sdi_window,
};
#[cfg(test)]
use self::execute::{image_mime_for_path, parse_save_outcome};

/// Detailed result returned by direct save and Save As operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveOutcome {
    pub path: PathBuf,
    pub synced_from_markdown: bool,
    pub synced_from_odt: bool,
    pub stripped_categories: Vec<String>,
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

#[cfg(test)]
mod tests;
