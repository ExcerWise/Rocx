#![forbid(unsafe_code)]

//! Single-source-of-truth catalog of Rocx-supported document types, presets, and edition identity.

use std::collections::BTreeSet;

use rocx_contracts::EditionInfo;
use rocx_io::FormatId;
use serde::{Deserialize, Serialize};

/// Logical grouping shown in the installer wizard and Settings → File Associations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AssociationGroup {
    /// Native OOXML Word documents and templates (`.docx`, `.dotx`, `.docm`, `.dotm`).
    NativeWord,
    /// Legacy Word, OpenDocument, RTF, and WordPerfect formats.
    OfficeAndRichText,
    /// Markdown and plain text documents.
    MarkdownAndText,
    /// Web HTML, EPUB e-books, and PDF import.
    WebEbookAndPdf,
}

impl AssociationGroup {
    /// Ordered groups for UI presentation.
    pub const ALL: [Self; 4] = [
        Self::NativeWord,
        Self::OfficeAndRichText,
        Self::MarkdownAndText,
        Self::WebEbookAndPdf,
    ];

    /// Localization key for the group heading in `rocx-i18n`.
    #[must_use]
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::NativeWord => "dialogs.settings.assocGroupNative",
            Self::OfficeAndRichText => "dialogs.settings.assocGroupOffice",
            Self::MarkdownAndText => "dialogs.settings.assocGroupText",
            Self::WebEbookAndPdf => "dialogs.settings.assocGroupWebPdf",
        }
    }

    /// Fallback English group heading for standalone installer UI.
    #[must_use]
    pub const fn display_name(self) -> &'static str {
        match self {
            Self::NativeWord => "Native Word Documents",
            Self::OfficeAndRichText => "Office & Rich Text Formats",
            Self::MarkdownAndText => "Markdown & Plain Text",
            Self::WebEbookAndPdf => "Web, E-Book & PDF",
        }
    }
}

/// One-click file association preset offered during installation and in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum AssociationPreset {
    /// Register no document types by default.
    None,
    /// Register `.docx` and `.dotx` only.
    #[default]
    Recommended,
    /// Register native Word plus Office/OpenDocument/RTF/WordPerfect formats.
    Office,
    /// Register all 15 supported importable document formats.
    All,
}

/// macOS `CFBundleTypeRole` declaration for a document type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MacosTypeRole {
    /// Rocx both imports and edits/exports the format.
    Editor,
    /// Rocx imports the format into an editable document without direct native round-trip export.
    Viewer,
}

impl MacosTypeRole {
    /// Returns `"Editor"` or `"Viewer"` for `Info.plist`.
    #[must_use]
    pub const fn as_plist_str(self) -> &'static str {
        match self {
            Self::Editor => "Editor",
            Self::Viewer => "Viewer",
        }
    }
}

/// Complete cross-platform registration specification for one built-in [`FormatId`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentAssociationSpec {
    /// Canonical [`FormatId`] in `rocx-io`.
    pub format: FormatId,
    /// Stable lowercase identifier (`"docx"`, `"markdown"`, etc.).
    pub id: &'static str,
    /// Human-readable file type name used in Windows ProgIDs, macOS `Info.plist`, and UI.
    pub display_name: &'static str,
    /// UI category grouping.
    pub group: AssociationGroup,
    /// File extensions without leading dot; index `0` is the primary extension.
    pub extensions: &'static [&'static str],
    /// Associated MIME types; index `0` is the primary MIME type.
    pub mime_types: &'static [&'static str],
    /// macOS Uniform Type Identifiers claimed in `CFBundleDocumentTypes`.
    pub macos_utis: &'static [&'static str],
    /// macOS `CFBundleTypeRole`.
    pub macos_role: MacosTypeRole,
    /// Windows ProgID suffix (`<prefix>.<suffix>`, e.g. `Rocx.docx`).
    pub windows_prog_id_suffix: &'static str,
    /// `true` for `.dotx`/`.dotm` templates (registers `New` default verb + `Edit` secondary verb).
    pub is_template: bool,
    /// `true` when the format imports into an editable document rather than native save-back.
    pub import_only: bool,
}

/// Canonical catalog of all 15 built-in importable formats in [`rocx_io::FormatRegistry`].
pub const ASSOCIATION_CATALOG: &[DocumentAssociationSpec] = &[
    DocumentAssociationSpec {
        format: FormatId::Docx,
        id: "docx",
        display_name: "Word Document",
        group: AssociationGroup::NativeWord,
        extensions: &["docx"],
        mime_types: &["application/vnd.openxmlformats-officedocument.wordprocessingml.document"],
        macos_utis: &["org.openxmlformats.wordprocessingml.document"],
        macos_role: MacosTypeRole::Editor,
        windows_prog_id_suffix: "docx",
        is_template: false,
        import_only: false,
    },
    DocumentAssociationSpec {
        format: FormatId::Dotx,
        id: "dotx",
        display_name: "Word Template",
        group: AssociationGroup::NativeWord,
        extensions: &["dotx"],
        mime_types: &["application/vnd.openxmlformats-officedocument.wordprocessingml.template"],
        macos_utis: &["org.openxmlformats.wordprocessingml.template"],
        macos_role: MacosTypeRole::Editor,
        windows_prog_id_suffix: "dotx",
        is_template: true,
        import_only: false,
    },
    DocumentAssociationSpec {
        format: FormatId::Docm,
        id: "docm",
        display_name: "Word Macro-Enabled Document",
        group: AssociationGroup::NativeWord,
        extensions: &["docm"],
        mime_types: &["application/vnd.ms-word.document.macroEnabled.12"],
        macos_utis: &["org.openxmlformats.wordprocessingml.document.macroenabled"],
        macos_role: MacosTypeRole::Editor,
        windows_prog_id_suffix: "docm",
        is_template: false,
        import_only: false,
    },
    DocumentAssociationSpec {
        format: FormatId::Dotm,
        id: "dotm",
        display_name: "Word Macro-Enabled Template",
        group: AssociationGroup::NativeWord,
        extensions: &["dotm"],
        mime_types: &["application/vnd.ms-word.template.macroEnabled.12"],
        macos_utis: &["org.openxmlformats.wordprocessingml.template.macroenabled"],
        macos_role: MacosTypeRole::Editor,
        windows_prog_id_suffix: "dotm",
        is_template: true,
        import_only: false,
    },
    DocumentAssociationSpec {
        format: FormatId::Doc,
        id: "doc",
        display_name: "Word 97-2003 Document",
        group: AssociationGroup::OfficeAndRichText,
        extensions: &["doc"],
        mime_types: &["application/msword"],
        macos_utis: &["com.microsoft.word.doc"],
        macos_role: MacosTypeRole::Viewer,
        windows_prog_id_suffix: "doc",
        is_template: false,
        import_only: true,
    },
    DocumentAssociationSpec {
        format: FormatId::Odt,
        id: "odt",
        display_name: "OpenDocument Text",
        group: AssociationGroup::OfficeAndRichText,
        extensions: &["odt"],
        mime_types: &["application/vnd.oasis.opendocument.text"],
        macos_utis: &["org.oasis-open.opendocument.text"],
        macos_role: MacosTypeRole::Editor,
        windows_prog_id_suffix: "odt",
        is_template: false,
        import_only: false,
    },
    DocumentAssociationSpec {
        format: FormatId::Fodt,
        id: "fodt",
        display_name: "Flat OpenDocument Text",
        group: AssociationGroup::OfficeAndRichText,
        extensions: &["fodt"],
        mime_types: &["application/vnd.oasis.opendocument.text-flat-xml"],
        macos_utis: &["org.oasis-open.opendocument.text-flat-xml"],
        macos_role: MacosTypeRole::Editor,
        windows_prog_id_suffix: "fodt",
        is_template: false,
        import_only: false,
    },
    DocumentAssociationSpec {
        format: FormatId::Hwpx,
        id: "hwpx",
        display_name: "Hancom Hangul Document",
        group: AssociationGroup::OfficeAndRichText,
        extensions: &["hwpx"],
        mime_types: &["application/hwp+zip"],
        macos_utis: &["com.hancom.hwpx"],
        macos_role: MacosTypeRole::Editor,
        windows_prog_id_suffix: "hwpx",
        is_template: false,
        import_only: false,
    },
    DocumentAssociationSpec {
        format: FormatId::Rtf,
        id: "rtf",
        display_name: "Rich Text Format",
        group: AssociationGroup::OfficeAndRichText,
        extensions: &["rtf"],
        mime_types: &["application/rtf", "text/rtf"],
        macos_utis: &["public.rtf"],
        macos_role: MacosTypeRole::Editor,
        windows_prog_id_suffix: "rtf",
        is_template: false,
        import_only: false,
    },
    DocumentAssociationSpec {
        format: FormatId::Wpd,
        id: "wpd",
        display_name: "WordPerfect Document",
        group: AssociationGroup::OfficeAndRichText,
        extensions: &["wpd", "wp", "wp5", "wp6"],
        mime_types: &[
            "application/vnd.wordperfect",
            "application/wordperfect",
            "application/x-wordperfect",
        ],
        macos_utis: &["com.corel.wordperfect.doc"],
        macos_role: MacosTypeRole::Viewer,
        windows_prog_id_suffix: "wpd",
        is_template: false,
        import_only: true,
    },
    DocumentAssociationSpec {
        format: FormatId::Markdown,
        id: "markdown",
        display_name: "Markdown Document",
        group: AssociationGroup::MarkdownAndText,
        extensions: &["md", "markdown"],
        mime_types: &["text/markdown", "text/x-markdown"],
        macos_utis: &["net.daringfireball.markdown"],
        macos_role: MacosTypeRole::Editor,
        windows_prog_id_suffix: "md",
        is_template: false,
        import_only: false,
    },
    DocumentAssociationSpec {
        format: FormatId::PlainText,
        id: "txt",
        display_name: "Plain Text Document",
        group: AssociationGroup::MarkdownAndText,
        extensions: &["txt"],
        mime_types: &["text/plain"],
        macos_utis: &["public.plain-text"],
        macos_role: MacosTypeRole::Editor,
        windows_prog_id_suffix: "txt",
        is_template: false,
        import_only: false,
    },
    DocumentAssociationSpec {
        format: FormatId::Html,
        id: "html",
        display_name: "Web Page (HTML)",
        group: AssociationGroup::WebEbookAndPdf,
        extensions: &["html", "htm"],
        mime_types: &["text/html", "application/xhtml+xml"],
        macos_utis: &["public.html"],
        macos_role: MacosTypeRole::Editor,
        windows_prog_id_suffix: "html",
        is_template: false,
        import_only: false,
    },
    DocumentAssociationSpec {
        format: FormatId::Epub,
        id: "epub",
        display_name: "EPUB E-Book",
        group: AssociationGroup::WebEbookAndPdf,
        extensions: &["epub"],
        mime_types: &["application/epub+zip"],
        macos_utis: &["org.idpf.epub-container"],
        macos_role: MacosTypeRole::Editor,
        windows_prog_id_suffix: "epub",
        is_template: false,
        import_only: false,
    },
    DocumentAssociationSpec {
        format: FormatId::Pdf,
        id: "pdf",
        display_name: "PDF Document",
        group: AssociationGroup::WebEbookAndPdf,
        extensions: &["pdf"],
        mime_types: &["application/pdf"],
        macos_utis: &["com.adobe.pdf"],
        macos_role: MacosTypeRole::Viewer,
        windows_prog_id_suffix: "pdf",
        is_template: false,
        import_only: true,
    },
];

/// Imported UTI declarations needed on macOS for document formats without universal system UTIs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacosImportedUtiSpec {
    /// UTI identifier.
    pub identifier: &'static str,
    /// Human-readable description.
    pub description: &'static str,
    /// Parent UTI conformance list.
    pub conforms_to: &'static [&'static str],
    /// Extensions bound to this UTI.
    pub extensions: &'static [&'static str],
    /// MIME types bound to this UTI.
    pub mime_types: &'static [&'static str],
}

/// Imported UTIs declared in `Info.plist`.
pub const MACOS_IMPORTED_UTIS: &[MacosImportedUtiSpec] = &[
    MacosImportedUtiSpec {
        identifier: "org.oasis-open.opendocument.text",
        description: "OpenDocument Text",
        conforms_to: &["public.data", "public.composite-content"],
        extensions: &["odt"],
        mime_types: &["application/vnd.oasis.opendocument.text"],
    },
    MacosImportedUtiSpec {
        identifier: "org.oasis-open.opendocument.text-flat-xml",
        description: "Flat OpenDocument Text",
        conforms_to: &["public.xml"],
        extensions: &["fodt"],
        mime_types: &["application/vnd.oasis.opendocument.text-flat-xml"],
    },
    MacosImportedUtiSpec {
        identifier: "com.hancom.hwpx",
        description: "Hancom Hangul Document",
        conforms_to: &["public.data", "public.composite-content"],
        extensions: &["hwpx"],
        mime_types: &["application/hwp+zip"],
    },
    MacosImportedUtiSpec {
        identifier: "com.corel.wordperfect.doc",
        description: "WordPerfect Document",
        conforms_to: &["public.data"],
        extensions: &["wpd", "wp", "wp5", "wp6"],
        mime_types: &["application/vnd.wordperfect"],
    },
    MacosImportedUtiSpec {
        identifier: "net.daringfireball.markdown",
        description: "Markdown Document",
        conforms_to: &["public.plain-text"],
        extensions: &["md", "markdown"],
        mime_types: &["text/markdown"],
    },
    MacosImportedUtiSpec {
        identifier: "org.idpf.epub-container",
        description: "EPUB E-Book",
        conforms_to: &["public.data", "public.composite-content"],
        extensions: &["epub"],
        mime_types: &["application/epub+zip"],
    },
];

/// Returns the [`DocumentAssociationSpec`] matching `format`, if it is in the catalog.
#[must_use]
pub fn spec_for_format(format: &FormatId) -> Option<&'static DocumentAssociationSpec> {
    ASSOCIATION_CATALOG
        .iter()
        .find(|spec| &spec.format == format)
}

/// Resolves a format ID string (`"markdown"`, `"txt"`) or extension (`"md"`, `".docx"`) to a spec.
#[must_use]
pub fn spec_for_token(token: &str) -> Option<&'static DocumentAssociationSpec> {
    let clean = token.trim().trim_start_matches('.');
    if clean.is_empty() {
        return None;
    }
    ASSOCIATION_CATALOG.iter().find(|spec| {
        spec.id.eq_ignore_ascii_case(clean)
            || spec
                .extensions
                .iter()
                .any(|ext| ext.eq_ignore_ascii_case(clean))
    })
}

/// Validated, deterministic selection of document formats to register with the host OS.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AssociationSelection {
    formats: BTreeSet<FormatId>,
}

impl AssociationSelection {
    /// Creates an empty selection (register no document types).
    #[must_use]
    pub const fn empty() -> Self {
        Self {
            formats: BTreeSet::new(),
        }
    }

    /// Creates a selection matching `preset`.
    #[must_use]
    pub fn from_preset(preset: AssociationPreset) -> Self {
        let mut formats = BTreeSet::new();
        for spec in ASSOCIATION_CATALOG {
            let include = match preset {
                AssociationPreset::None => false,
                AssociationPreset::Recommended => {
                    matches!(spec.format, FormatId::Docx | FormatId::Dotx)
                }
                AssociationPreset::Office => matches!(
                    spec.group,
                    AssociationGroup::NativeWord | AssociationGroup::OfficeAndRichText
                ),
                AssociationPreset::All => true,
            };
            if include {
                formats.insert(spec.format.clone());
            }
        }
        Self { formats }
    }

    /// Builds a selection from an explicit set of [`FormatId`]s, ignoring unknown custom IDs.
    #[must_use]
    pub fn from_formats<I>(iter: I) -> Self
    where
        I: IntoIterator<Item = FormatId>,
    {
        let mut formats = BTreeSet::new();
        for fmt in iter {
            if spec_for_format(&fmt).is_some() {
                formats.insert(fmt);
            }
        }
        Self { formats }
    }

    /// Parses `"none"`, `"recommended"`, `"office"`, `"all"`, or comma-separated extensions/IDs.
    pub fn parse_cli_spec(raw: &str) -> Result<Self, String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err("association specification must not be empty".to_owned());
        }
        if trimmed.eq_ignore_ascii_case("none") {
            return Ok(Self::from_preset(AssociationPreset::None));
        }
        if trimmed.eq_ignore_ascii_case("recommended") {
            return Ok(Self::from_preset(AssociationPreset::Recommended));
        }
        if trimmed.eq_ignore_ascii_case("office") {
            return Ok(Self::from_preset(AssociationPreset::Office));
        }
        if trimmed.eq_ignore_ascii_case("all") {
            return Ok(Self::from_preset(AssociationPreset::All));
        }

        let mut formats = BTreeSet::new();
        for part in trimmed.split(',') {
            let token = part.trim();
            let Some(spec) = spec_for_token(token) else {
                return Err(format!(
                    "unsupported document format or extension `{token}`"
                ));
            };
            formats.insert(spec.format.clone());
        }
        Ok(Self { formats })
    }

    /// Returns `true` when `format` is selected.
    #[must_use]
    pub fn contains(&self, format: &FormatId) -> bool {
        self.formats.contains(format)
    }

    /// Inserts or removes `format` according to `enabled`.
    pub fn set_enabled(&mut self, format: FormatId, enabled: bool) {
        if spec_for_format(&format).is_none() {
            return;
        }
        if enabled {
            self.formats.insert(format);
        } else {
            self.formats.remove(&format);
        }
    }

    /// Returns `true` when no formats are selected.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.formats.is_empty()
    }

    /// Returns the number of selected formats.
    #[must_use]
    pub fn len(&self) -> usize {
        self.formats.len()
    }

    /// Returns all selected specs in canonical catalog order.
    #[must_use]
    pub fn specs(&self) -> Vec<&'static DocumentAssociationSpec> {
        ASSOCIATION_CATALOG
            .iter()
            .filter(|spec| self.formats.contains(&spec.format))
            .collect()
    }

    /// Returns the selected [`FormatId`] set.
    #[must_use]
    pub const fn formats(&self) -> &BTreeSet<FormatId> {
        &self.formats
    }

    /// Returns the stable ID strings (`"docx"`, `"markdown"`, etc.) in deterministic order.
    #[must_use]
    pub fn format_ids(&self) -> Vec<String> {
        self.specs()
            .into_iter()
            .map(|spec| spec.id.to_owned())
            .collect()
    }

    /// Returns all deduplicated file extensions (without leading dot) covered by this selection.
    #[must_use]
    pub fn extensions(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for spec in self.specs() {
            for ext in spec.extensions {
                if !out.contains(ext) {
                    out.push(*ext);
                }
            }
        }
        out
    }

    /// Returns all deduplicated MIME types covered by this selection.
    #[must_use]
    pub fn mime_types(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        for spec in self.specs() {
            for mime in spec.mime_types {
                if !out.contains(mime) {
                    out.push(*mime);
                }
            }
        }
        out
    }

    /// Returns the matching [`AssociationPreset`] if this selection equals one exactly.
    #[must_use]
    pub fn matching_preset(&self) -> Option<AssociationPreset> {
        [
            AssociationPreset::None,
            AssociationPreset::Recommended,
            AssociationPreset::Office,
            AssociationPreset::All,
        ]
        .into_iter()
        .find(|&preset| *self == Self::from_preset(preset))
    }
}

/// Edition-parameterized installation identity enabling Community (`Rocx`) and derivative editions
/// (such as `Rocx Pro` with WiX v4) to share the same installer engine without forking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallIdentity {
    /// Machine-readable edition descriptor.
    pub edition: EditionInfo,
    /// Semantic product version string (`CARGO_PKG_VERSION`).
    pub version: String,
    /// Reverse-DNS bundle/application/AppUserModel ID (e.g. `"dev.hefaistos68.rocx"`).
    pub bundle_id: String,
    /// Windows ProgID prefix (`"Rocx"` -> `Rocx.docx`).
    pub prog_id_prefix: String,
    /// Windows/macOS/Linux folder/bundle stem (`"Rocx"`).
    pub app_folder_name: String,
    /// Publisher display name.
    pub publisher: String,
    /// Product support URL.
    pub homepage: String,
    /// Sandbox worker executable stem (`"rocx-sandbox-worker"`).
    pub sandbox_worker_name: String,
    /// Installer executable stem (`"rocx-installer"`).
    pub installer_binary_name: String,
    /// Windows registry RegisteredApplications name (`"Rocx"`).
    pub registered_app_name: String,
    /// Short desktop entry comment / capabilities description.
    pub description: String,
}

impl InstallIdentity {
    /// Returns the standard MIT Community edition install identity for `version`.
    #[must_use]
    pub fn community(version: impl Into<String>) -> Self {
        Self {
            edition: EditionInfo::COMMUNITY,
            version: version.into(),
            bundle_id: "dev.hefaistos68.rocx".to_owned(),
            prog_id_prefix: "Rocx".to_owned(),
            app_folder_name: "Rocx".to_owned(),
            publisher: "Hefaistos68".to_owned(),
            homepage: "https://rocx.dev".to_owned(),
            sandbox_worker_name: "rocx-sandbox-worker".to_owned(),
            installer_binary_name: "rocx-installer".to_owned(),
            registered_app_name: "Rocx".to_owned(),
            description: "Native Rust document editor with lossless OOXML fidelity".to_owned(),
        }
    }

    /// Returns the desktop executable file name for the current or target OS.
    #[must_use]
    pub fn desktop_exe_name(&self, windows: bool) -> String {
        exe_name(self.edition.binary_name, windows)
    }

    /// Returns the CLI executable file name.
    #[must_use]
    pub fn cli_exe_name(&self, windows: bool) -> String {
        exe_name(self.edition.cli_name, windows)
    }

    /// Returns the sandbox worker executable file name.
    #[must_use]
    pub fn worker_exe_name(&self, windows: bool) -> String {
        exe_name(&self.sandbox_worker_name, windows)
    }

    /// Returns the installer executable file name.
    #[must_use]
    pub fn installer_exe_name(&self, windows: bool) -> String {
        exe_name(&self.installer_binary_name, windows)
    }

    /// Returns the full Windows ProgID for `spec` (e.g., `"Rocx.docx"`).
    #[must_use]
    pub fn windows_prog_id(&self, spec: &DocumentAssociationSpec) -> String {
        format!("{}.{}", self.prog_id_prefix, spec.windows_prog_id_suffix)
    }

    /// Returns the Linux `.desktop` filename (`"<bundle_id>.desktop"`).
    #[must_use]
    pub fn linux_desktop_filename(&self) -> String {
        format!("{}.desktop", self.bundle_id)
    }

    /// Returns the Linux Shared MIME XML filename (`"<bundle_id>.xml"`).
    #[must_use]
    pub fn linux_mime_xml_filename(&self) -> String {
        format!("{}.xml", self.bundle_id)
    }

    /// Returns the macOS `.app` bundle directory name (`"<display_name>.app"`).
    #[must_use]
    pub fn macos_bundle_dir_name(&self) -> String {
        format!("{}.app", self.app_folder_name)
    }

    /// Returns the macOS `.icns` asset filename (`"<app_folder_name>.icns"`).
    #[must_use]
    pub fn macos_icns_filename(&self) -> String {
        format!("{}.icns", self.app_folder_name)
    }
}

fn exe_name(stem: &str, windows: bool) -> String {
    if windows {
        format!("{stem}.exe")
    } else {
        stem.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use rocx_io::FormatRegistry;

    use super::{
        ASSOCIATION_CATALOG, AssociationGroup, AssociationPreset, AssociationSelection,
        InstallIdentity, spec_for_format, spec_for_token,
    };

    #[test]
    fn catalog_covers_every_builtin_importer_with_valid_metadata() {
        let registry = FormatRegistry::with_builtin_codecs();
        let builtin_importers: BTreeSet<_> = registry.importer_formats().cloned().collect();
        let catalog_formats: BTreeSet<_> = ASSOCIATION_CATALOG
            .iter()
            .map(|s| s.format.clone())
            .collect();

        assert_eq!(catalog_formats, builtin_importers);
        assert_eq!(ASSOCIATION_CATALOG.len(), 15);

        let mut seen_ids = BTreeSet::new();
        let mut seen_exts = BTreeSet::new();
        let mut seen_prog_ids = BTreeSet::new();
        for spec in ASSOCIATION_CATALOG {
            assert!(seen_ids.insert(spec.id), "duplicate id {}", spec.id);
            assert!(!spec.extensions.is_empty());
            assert!(!spec.mime_types.is_empty());
            assert!(!spec.macos_utis.is_empty());
            assert!(seen_prog_ids.insert(spec.windows_prog_id_suffix));
            for ext in spec.extensions {
                assert!(!ext.starts_with('.'));
                assert!(seen_exts.insert(*ext), "duplicate ext {ext}");
            }
            assert_eq!(spec_for_format(&spec.format).map(|s| s.id), Some(spec.id));
            assert_eq!(spec_for_token(spec.id).map(|s| s.id), Some(spec.id));
        }
        assert_eq!(seen_exts.len(), 20);
    }

    #[test]
    fn macro_formats_have_expected_metadata_and_preset_membership() {
        let docm = spec_for_format(&rocx_io::FormatId::Docm).expect("docm spec");
        assert!(!docm.is_template);
        assert!(!docm.import_only);
        assert_eq!(docm.extensions, &["docm"]);

        let dotm = spec_for_format(&rocx_io::FormatId::Dotm).expect("dotm spec");
        assert!(dotm.is_template);
        assert!(!dotm.import_only);
        assert_eq!(dotm.extensions, &["dotm"]);

        let rec = AssociationSelection::from_preset(AssociationPreset::Recommended);
        assert!(!rec.contains(&rocx_io::FormatId::Docm));
        assert!(!rec.contains(&rocx_io::FormatId::Dotm));

        let office = AssociationSelection::from_preset(AssociationPreset::Office);
        assert!(office.contains(&rocx_io::FormatId::Docm));
        assert!(office.contains(&rocx_io::FormatId::Dotm));

        let all = AssociationSelection::from_preset(AssociationPreset::All);
        assert!(all.contains(&rocx_io::FormatId::Docm));
        assert!(all.contains(&rocx_io::FormatId::Dotm));

        let macro_csv = AssociationSelection::parse_cli_spec("docm, .dotm").expect("parse macro");
        assert_eq!(macro_csv.format_ids(), vec!["docm", "dotm"]);
        assert_eq!(macro_csv.extensions(), vec!["docm", "dotm"]);
    }

    #[test]
    fn presets_and_cli_specs_parse_and_toggle_deterministically() {
        let none = AssociationSelection::from_preset(AssociationPreset::None);
        assert!(none.is_empty());
        assert_eq!(none.matching_preset(), Some(AssociationPreset::None));

        let rec = AssociationSelection::from_preset(AssociationPreset::Recommended);
        assert_eq!(rec.extensions(), vec!["docx", "dotx"]);
        assert_eq!(rec.matching_preset(), Some(AssociationPreset::Recommended));

        let office = AssociationSelection::from_preset(AssociationPreset::Office);
        assert_eq!(office.len(), 10);
        assert_eq!(office.matching_preset(), Some(AssociationPreset::Office));

        let all = AssociationSelection::from_preset(AssociationPreset::All);
        assert_eq!(all.len(), 15);
        assert_eq!(all.matching_preset(), Some(AssociationPreset::All));

        let custom = AssociationSelection::parse_cli_spec(".docx, md, wp6").expect("parse csv");
        assert_eq!(custom.len(), 3);
        assert_eq!(custom.matching_preset(), None);
        assert_eq!(custom.format_ids(), vec!["docx", "wpd", "markdown"]);

        assert!(AssociationSelection::parse_cli_spec("").is_err());
        assert!(AssociationSelection::parse_cli_spec("docx,unknownfmt").is_err());

        let mut mutable = rec.clone();
        mutable.set_enabled(rocx_io::FormatId::Pdf, true);
        assert!(mutable.contains(&rocx_io::FormatId::Pdf));
        mutable.set_enabled(rocx_io::FormatId::Pdf, false);
        assert_eq!(mutable, rec);

        for group in AssociationGroup::ALL {
            assert!(!group.display_name().is_empty());
            assert!(group.label_key().starts_with("dialogs.settings."));
        }
    }

    #[test]
    fn community_identity_produces_expected_platform_names() {
        let id = InstallIdentity::community("0.1.0");
        assert_eq!(id.desktop_exe_name(true), "rocx.exe");
        assert_eq!(id.desktop_exe_name(false), "rocx");
        assert_eq!(id.cli_exe_name(true), "rocx-cli.exe");
        assert_eq!(id.worker_exe_name(false), "rocx-sandbox-worker");
        assert_eq!(id.installer_exe_name(true), "rocx-installer.exe");
        assert_eq!(id.linux_desktop_filename(), "dev.hefaistos68.rocx.desktop");
        assert_eq!(id.linux_mime_xml_filename(), "dev.hefaistos68.rocx.xml");
        assert_eq!(id.macos_bundle_dir_name(), "Rocx.app");
        assert_eq!(id.macos_icns_filename(), "Rocx.icns");
        let docx = spec_for_token("docx").unwrap();
        assert_eq!(id.windows_prog_id(docx), "Rocx.docx");
    }
}
