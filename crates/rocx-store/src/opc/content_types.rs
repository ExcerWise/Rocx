use std::collections::{BTreeMap, HashMap, HashSet};

use rocx_contracts::{EngineError, ImportWarning, ImportWarningKind, PartId, ResourceLimits};
use serde::{Deserialize, Serialize};

use crate::errors::{PackageInvariantCode, StoreError, WarningCollector};
use crate::namespaces::XmlNamespace;
use crate::opc_names::{normalize_part_name, part_name_key};
use crate::xml::{RawXmlElement, RawXmlNode, read_xml_bounded};

const MAX_CONTENT_TYPE_RECORDS: usize = 100_000;

/// Content type for a WordprocessingML main document (`.docx`).
pub const CONTENT_TYPE_DOCUMENT_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml";
/// Content type for a WordprocessingML template main document (`.dotx`).
pub const CONTENT_TYPE_TEMPLATE_MAIN: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.template.main+xml";
/// Content type for a macro-enabled WordprocessingML main document (`.docm`).
pub const CONTENT_TYPE_DOCUMENT_MACRO_MAIN: &str =
    "application/vnd.ms-word.document.macroEnabled.main+xml";
/// Content type for a macro-enabled WordprocessingML template (`.dotm`).
pub const CONTENT_TYPE_TEMPLATE_MACRO_MAIN: &str =
    "application/vnd.ms-word.template.macroEnabledTemplate.main+xml";
/// Content type for an embedded VBA project binary (`word/vbaProject.bin`).
pub const CONTENT_TYPE_VBA_PROJECT: &str = "application/vnd.ms-office.vbaProject";
/// Content type for VBA project metadata XML (`word/vbaData.xml`).
pub const CONTENT_TYPE_VBA_DATA: &str = "application/vnd.ms-word.vbaData+xml";
/// Content type for ActiveX control XML descriptors (`word/activeX/activeX*.xml`).
pub const CONTENT_TYPE_ACTIVEX_XML: &str = "application/vnd.ms-office.activeX+xml";
/// Content type for ActiveX control binary payloads (`word/activeX/activeX*.bin`).
pub const CONTENT_TYPE_ACTIVEX_BIN: &str = "application/vnd.ms-office.activeX";
/// Content type for OPC relationships parts (`.rels`).
pub const CONTENT_TYPE_RELS: &str = "application/vnd.openxmlformats-package.relationships+xml";
/// Content type for OPC digital signature origin part (`_xmlsignatures/origin.sigs`).
pub const CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN: &str =
    "application/vnd.openxmlformats-package.digital-signature-origin";
/// Content type for OPC XML digital signature parts (`_xmlsignatures/sig*.xml`).
pub const CONTENT_TYPE_DIGITAL_SIGNATURE_XML: &str =
    "application/vnd.openxmlformats-package.digital-signature-xmlsignature+xml";
/// Content type for OPC digital signature X.509 certificate parts (`_xmlsignatures/*.cer`).
pub const CONTENT_TYPE_DIGITAL_SIGNATURE_CERTIFICATE: &str =
    "application/vnd.openxmlformats-package.digital-signature-certificate";
/// Generic XML content type.
pub const CONTENT_TYPE_XML: &str = "application/xml";
/// Content type for `customXml/itemProps*.xml`.
pub const CONTENT_TYPE_CUSTOM_XML_PROPS: &str =
    "application/vnd.openxmlformats-officedocument.customXmlProperties+xml";
/// Content type for `word/styles.xml`.
pub const CONTENT_TYPE_STYLES: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.styles+xml";
/// Content type for `word/settings.xml`.
pub const CONTENT_TYPE_SETTINGS: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.settings+xml";
/// Content type for `word/webSettings.xml`.
pub const CONTENT_TYPE_WEB_SETTINGS: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.webSettings+xml";
/// Content type for `word/fontTable.xml`.
pub const CONTENT_TYPE_FONT_TABLE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.fontTable+xml";
/// Content type for `word/glossary/document.xml`.
pub const CONTENT_TYPE_GLOSSARY_DOCUMENT: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document.glossary+xml";
/// Content type for obfuscated embedded fonts (`word/fonts/*.odttf`).
pub const CONTENT_TYPE_ODTTF: &str =
    "application/vnd.openxmlformats-officedocument.obfuscatedFont";
/// Content type for plain TrueType embedded fonts (`word/fonts/*.ttf`).
pub const CONTENT_TYPE_TTF: &str = "application/x-font-ttf";
/// Content type for `word/customizations.xml` (`[MS-OE376]`).
pub const CONTENT_TYPE_KEYMAP_CUSTOMIZATIONS: &str =
    "application/vnd.ms-word.keyMapCustomizations+xml";
/// Content type for `word/numbering.xml`.
pub const CONTENT_TYPE_NUMBERING: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.numbering+xml";
/// Content type for header parts.
pub const CONTENT_TYPE_HEADER: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.header+xml";
/// Content type for footer parts.
pub const CONTENT_TYPE_FOOTER: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.footer+xml";
/// Content type for `word/footnotes.xml`.
pub const CONTENT_TYPE_FOOTNOTES: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.footnotes+xml";
/// Content type for `word/endnotes.xml`.
pub const CONTENT_TYPE_ENDNOTES: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.endnotes+xml";
/// Content type for `word/comments.xml`.
pub const CONTENT_TYPE_COMMENTS: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml";
/// Content type for `word/commentsExtended.xml`.
pub const CONTENT_TYPE_COMMENTS_EXTENDED: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.commentsExtended+xml";
/// Content type for `word/commentsIds.xml`.
pub const CONTENT_TYPE_COMMENTS_IDS: &str = "application/vnd.ms-word.commentsIds+xml";
/// Content type for `word/commentsExtensible.xml`.
pub const CONTENT_TYPE_COMMENTS_EXTENSIBLE: &str = "application/vnd.ms-word.commentsExtensible+xml";
/// Content type for `word/people.xml`.
pub const CONTENT_TYPE_PEOPLE: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.people+xml";
/// Content type for theme parts.
pub const CONTENT_TYPE_THEME: &str = "application/vnd.openxmlformats-officedocument.theme+xml";
/// Content type for OPC core properties (`docProps/core.xml`).
pub const CONTENT_TYPE_CORE_PROPERTIES: &str =
    "application/vnd.openxmlformats-package.core-properties+xml";
/// Content type for OOXML extended application properties (`docProps/app.xml`).
pub const CONTENT_TYPE_EXTENDED_PROPERTIES: &str =
    "application/vnd.openxmlformats-officedocument.extended-properties+xml";
/// Content type for OOXML custom document properties (`docProps/custom.xml`).
pub const CONTENT_TYPE_CUSTOM_PROPERTIES: &str =
    "application/vnd.openxmlformats-officedocument.custom-properties+xml";
/// Content type for Word printer DEVMODE binary settings (`word/printerSettings/*.bin`).
pub const CONTENT_TYPE_PRINTER_SETTINGS: &str =
    "application/vnd.openxmlformats-officedocument.wordprocessingml.printerSettings";
/// Content type for DrawingML SmartArt diagram data parts (`word/diagrams/data*.xml`).
pub const CONTENT_TYPE_DIAGRAM_DATA: &str =
    "application/vnd.openxmlformats-officedocument.drawingml.diagramData+xml";
/// Content type for DrawingML SmartArt diagram layout parts (`word/diagrams/layout*.xml`).
pub const CONTENT_TYPE_DIAGRAM_LAYOUT: &str =
    "application/vnd.openxmlformats-officedocument.drawingml.diagramLayout+xml";
/// Content type for DrawingML SmartArt diagram color transform parts (`word/diagrams/colors*.xml`).
pub const CONTENT_TYPE_DIAGRAM_COLORS: &str =
    "application/vnd.openxmlformats-officedocument.drawingml.diagramColors+xml";
/// Content type for DrawingML SmartArt diagram quick style parts (`word/diagrams/quickStyle*.xml`).
pub const CONTENT_TYPE_DIAGRAM_QUICK_STYLE: &str =
    "application/vnd.openxmlformats-officedocument.drawingml.diagramStyle+xml";
/// Content type for DrawingML SmartArt diagram drawing parts (`word/diagrams/drawing*.xml`).
pub const CONTENT_TYPE_DIAGRAM_DRAWING: &str =
    "application/vnd.ms-office.drawingml.diagramDrawing+xml";

/// Main package flavor determined from the main document's content type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PackageKind {
    /// Standard Word document (`.docx`).
    Document,
    /// Word template (`.dotx`).
    Template,
    /// Macro-enabled Word document (`.docm`).
    MacroDocument,
    /// Macro-enabled Word template (`.dotm`).
    MacroTemplate,
}

impl PackageKind {
    /// Classifies a main document content type as `Document`, `Template`, `MacroDocument`, or
    /// `MacroTemplate`.
    #[must_use]
    pub fn from_content_type(content_type: &str) -> Option<Self> {
        let essence = mime_essence(content_type);
        if essence.eq_ignore_ascii_case(CONTENT_TYPE_DOCUMENT_MAIN) {
            Some(Self::Document)
        } else if essence.eq_ignore_ascii_case(CONTENT_TYPE_TEMPLATE_MAIN) {
            Some(Self::Template)
        } else if essence.eq_ignore_ascii_case(CONTENT_TYPE_DOCUMENT_MACRO_MAIN) {
            Some(Self::MacroDocument)
        } else if essence.eq_ignore_ascii_case(CONTENT_TYPE_TEMPLATE_MACRO_MAIN) {
            Some(Self::MacroTemplate)
        } else {
            None
        }
    }

    /// Returns the canonical main-document content type for this package kind.
    #[must_use]
    pub const fn main_content_type(self) -> &'static str {
        match self {
            Self::Document => CONTENT_TYPE_DOCUMENT_MAIN,
            Self::Template => CONTENT_TYPE_TEMPLATE_MAIN,
            Self::MacroDocument => CONTENT_TYPE_DOCUMENT_MACRO_MAIN,
            Self::MacroTemplate => CONTENT_TYPE_TEMPLATE_MACRO_MAIN,
        }
    }

    /// Returns `true` for template package kinds (`.dotx` or `.dotm`).
    #[must_use]
    pub const fn is_template(self) -> bool {
        matches!(self, Self::Template | Self::MacroTemplate)
    }

    /// Returns `true` for document package kinds (`.docx` or `.docm`).
    #[must_use]
    pub const fn is_document(self) -> bool {
        matches!(self, Self::Document | Self::MacroDocument)
    }

    /// Returns `true` for macro-enabled package kinds (`.docm` or `.dotm`).
    #[must_use]
    pub const fn is_macro_enabled(self) -> bool {
        matches!(self, Self::MacroDocument | Self::MacroTemplate)
    }

    /// Returns the macro-free counterpart of this package kind (`Document` or `Template`).
    #[must_use]
    pub const fn as_macro_free(self) -> Self {
        match self {
            Self::Document | Self::MacroDocument => Self::Document,
            Self::Template | Self::MacroTemplate => Self::Template,
        }
    }

    /// Returns the template counterpart preserving macro-enabled status (`Template` or `MacroTemplate`).
    #[must_use]
    pub const fn as_template(self) -> Self {
        match self {
            Self::Document | Self::Template => Self::Template,
            Self::MacroDocument | Self::MacroTemplate => Self::MacroTemplate,
        }
    }

    /// Returns the document counterpart preserving macro-enabled status (`Document` or `MacroDocument`).
    #[must_use]
    pub const fn as_document(self) -> Self {
        match self {
            Self::Document | Self::Template => Self::Document,
            Self::MacroDocument | Self::MacroTemplate => Self::MacroDocument,
        }
    }
}

/// Authored `<Default Extension="..." ContentType="..."/>` record in `[Content_Types].xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultRecord {
    /// Authored extension string.
    pub extension: String,
    /// Authored content type string.
    pub content_type: String,
    /// Document order index.
    pub order: usize,
}

/// Authored `<Override PartName="..." ContentType="..."/>` record in `[Content_Types].xml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverrideRecord {
    /// Authored `PartName` string.
    pub part_name: String,
    /// Authored content type string.
    pub content_type: String,
    /// Document order index.
    pub order: usize,
}

/// Resolved OPC `[Content_Types].xml` index preserving authored records and ignored/unconventional diagnostics.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ContentTypeIndex {
    defaults: Vec<DefaultRecord>,
    overrides: Vec<OverrideRecord>,
    by_extension: BTreeMap<String, String>,
    by_override: BTreeMap<String, String>,
    ignored_extensions: HashSet<String>,
    ignored_overrides: HashSet<String>,
}

impl ContentTypeIndex {
    /// Authored `<Default>` records in document order.
    #[must_use]
    pub fn defaults(&self) -> &[DefaultRecord] {
        &self.defaults
    }

    /// Authored `<Override>` records in document order.
    #[must_use]
    pub fn overrides(&self) -> &[OverrideRecord] {
        &self.overrides
    }

    /// Resolved ASCII-lowercased extension -> content type map.
    #[must_use]
    pub fn resolved_defaults(&self) -> &BTreeMap<String, String> {
        &self.by_extension
    }

    /// Resolved case-folded part key -> content type map.
    #[must_use]
    pub fn resolved_overrides(&self) -> &BTreeMap<String, String> {
        &self.by_override
    }

    /// Resolves a part's effective content type (`Override` beats `Default`).
    #[must_use]
    pub fn resolve(&self, part_name: &str) -> Option<&str> {
        let key = part_name_key(part_name);
        if let Some(ct) = self.by_override.get(&key) {
            return Some(ct.as_str());
        }
        let ext = part_extension_key(part_name)?;
        self.by_extension.get(&ext).map(String::as_str)
    }

    /// Returns `true` when `part_name`'s content type was decided by an ignored invalid record.
    #[must_use]
    pub fn is_governed_by_ignored(&self, part_name: &str) -> bool {
        let key = part_name_key(part_name);
        if self.by_override.contains_key(&key) {
            return false;
        }
        if self.ignored_overrides.contains(&key) {
            return true;
        }
        if let Some(ext) = part_extension_key(part_name) {
            return self.ignored_extensions.contains(&ext) && !self.by_extension.contains_key(&ext);
        }
        false
    }

    /// Validates that required package parts do not rely on ignored or unconventional MIME records.
    pub fn validate_required_parts(
        &self,
        main_document_part: &PartId,
        rels_parts: &[PartId],
        non_payload_targets: &[PartId],
    ) -> Result<(), StoreError> {
        self.check_required_part(main_document_part)?;
        for rels in rels_parts {
            self.check_required_part(rels)?;
        }
        for target in non_payload_targets {
            self.check_required_part(target)?;
        }
        Ok(())
    }

    fn check_required_part(&self, part: &PartId) -> Result<(), StoreError> {
        let name = part.as_str();
        if self.is_governed_by_ignored(name) {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                message: format!("required OPC part `{name}` has invalid content type"),
            });
        }
        let Some(ct) = self.resolve(name) else {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                message: format!("required OPC part `{name}` is missing a content type"),
            });
        };
        if !is_conventional_mime(ct) {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                message: format!("required OPC part `{name}` has unconventional MIME type `{ct}`"),
            });
        }
        Ok(())
    }

    /// Inserts or updates a `<Default>` extension mapping when it differs from the current one.
    ///
    /// Returns `Ok(true)` if the index changed.
    pub(crate) fn upsert_default(
        &mut self,
        extension: &str,
        content_type: &str,
    ) -> Result<bool, StoreError> {
        let key = extension_key(extension);
        if key.is_empty() || !is_conventional_mime(content_type) {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                message: format!("invalid Default content type `{content_type}` for `{extension}`"),
            });
        }
        if self.by_extension.get(&key).map(String::as_str) == Some(content_type) {
            return Ok(false);
        }
        self.ignored_extensions.remove(&key);
        self.by_extension
            .insert(key.clone(), content_type.to_owned());
        if let Some(rec) = self
            .defaults
            .iter_mut()
            .find(|r| extension_key(&r.extension) == key)
        {
            rec.content_type = content_type.to_owned();
        } else {
            let order = self.defaults.len() + self.overrides.len();
            self.defaults.push(DefaultRecord {
                extension: key,
                content_type: content_type.to_owned(),
                order,
            });
        }
        Ok(true)
    }

    /// Inserts or updates an `<Override>` part mapping. Returns `Ok(true)` if the index changed.
    pub(crate) fn upsert_override(
        &mut self,
        part_id: &PartId,
        content_type: &str,
    ) -> Result<bool, StoreError> {
        if !is_conventional_mime(content_type) {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                message: format!(
                    "invalid Override content type `{content_type}` for `{}`",
                    part_id.as_str()
                ),
            });
        }
        let key = part_name_key(part_id.as_str());
        if self.by_override.get(&key).map(String::as_str) == Some(content_type) {
            return Ok(false);
        }
        self.ignored_overrides.remove(&key);
        self.by_override
            .insert(key.clone(), content_type.to_owned());
        let authored_name = format!("/{}", part_id.as_str());
        if let Some(rec) = self.overrides.iter_mut().find(|r| {
            normalize_part_name(&r.part_name)
                .ok()
                .is_some_and(|p| part_name_key(p.as_str()) == key)
        }) {
            rec.content_type = content_type.to_owned();
        } else {
            let order = self.defaults.len() + self.overrides.len();
            self.overrides.push(OverrideRecord {
                part_name: authored_name,
                content_type: content_type.to_owned(),
                order,
            });
        }
        Ok(true)
    }

    /// Removes any `<Override>` for `part_name`. Returns `true` if one was present.
    pub(crate) fn remove_override(&mut self, part_name: &str) -> bool {
        let key = part_name_key(part_name);
        let removed_valid = self.by_override.remove(&key).is_some();
        let removed_ignored = self.ignored_overrides.remove(&key);
        self.overrides.retain(|rec| {
            normalize_part_name(&rec.part_name)
                .ok()
                .is_none_or(|p| part_name_key(p.as_str()) != key)
        });
        removed_valid || removed_ignored
    }

    /// Removes any `<Default>` for `extension`. Returns `true` if one was present.
    pub(crate) fn remove_default(&mut self, extension: &str) -> bool {
        let key = extension_key(extension);
        let removed_valid = self.by_extension.remove(&key).is_some();
        let removed_ignored = self.ignored_extensions.remove(&key);
        self.defaults
            .retain(|rec| extension_key(&rec.extension) != key);
        removed_valid || removed_ignored
    }

    /// Returns `true` when `ext_key` (ASCII-lowercased extension without `.`) has an ignored invalid-MIME `<Default>`.
    pub(crate) fn has_ignored_extension(&self, ext_key: &str) -> bool {
        self.ignored_extensions.contains(ext_key)
    }

    /// Returns `true` when `key` (ASCII-lowercased normalized part name) has an ignored invalid-MIME `<Override>`.
    pub(crate) fn has_ignored_override(&self, key: &str) -> bool {
        self.ignored_overrides.contains(key)
    }

    /// Returns the ASCII-lowercased extension key for `part_name`, if any.
    pub(crate) fn extension_of(part_name: &str) -> Option<String> {
        part_extension_key(part_name)
    }
}

const fn is_rfc9110_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#'
                | b'$'
                | b'%'
                | b'&'
                | b'\''
                | b'*'
                | b'+'
                | b'-'
                | b'.'
                | b'^'
                | b'_'
                | b'`'
                | b'|'
                | b'~'
        )
}

const fn is_conventional_char(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#' | b'$' | b'&' | b'^' | b'_' | b'.' | b'+' | b'-'
        )
}

fn mime_essence(value: &str) -> &str {
    match value.split_once(';') {
        Some((head, _)) => head.trim_end_matches([' ', '\t']),
        None => value,
    }
}

/// Returns `true` when `value` matches RFC 9110 `type/subtype *(; param)` syntax (linear scan).
#[must_use]
pub fn is_valid_mime(value: &str) -> bool {
    let (essence, params_opt) = match value.split_once(';') {
        Some((head, tail)) => (head.trim_end_matches([' ', '\t']), Some(tail)),
        None => (value, None),
    };

    let Some((ty, sub)) = essence.split_once('/') else {
        return false;
    };
    if ty.is_empty()
        || sub.is_empty()
        || !ty.bytes().all(is_rfc9110_tchar)
        || !sub.bytes().all(is_rfc9110_tchar)
    {
        return false;
    }

    if let Some(params) = params_opt {
        for param in params.split(';') {
            if param.trim().is_empty() || param.bytes().any(|b| b.is_ascii_control()) {
                return false;
            }
        }
    }
    true
}

/// Returns `true` when `value` is valid MIME with alphanumeric-leading `type` and `subtype`.
#[must_use]
pub fn is_conventional_mime(value: &str) -> bool {
    if !is_valid_mime(value) {
        return false;
    }
    let essence = mime_essence(value);
    let Some((ty, sub)) = essence.split_once('/') else {
        return false;
    };
    ty.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && sub
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        && ty.bytes().all(is_conventional_char)
        && sub.bytes().all(is_conventional_char)
}

/// Returns `true` when `content_type` is an XML media type modeled as a canonical tree.
#[must_use]
pub fn is_modeled_xml_content_type(content_type: &str) -> bool {
    if !is_conventional_mime(content_type) {
        return false;
    }
    let essence = mime_essence(content_type);
    if essence.eq_ignore_ascii_case("image/svg+xml") {
        return false;
    }
    let Some((_, sub)) = essence.split_once('/') else {
        return false;
    };
    sub.eq_ignore_ascii_case("xml")
        || (sub.len() > 4 && sub.as_bytes()[sub.len() - 4..].eq_ignore_ascii_case(b"+xml"))
}

/// Returns `true` when `part_name` and `content_type` together represent a modeled XML part.
#[must_use]
pub fn is_modeled_xml_part(part_name: &str, content_type: &str) -> bool {
    if part_name_key(part_name) == "[content_types].xml" {
        return false;
    }
    is_modeled_xml_content_type(content_type)
}

fn extension_key(ext: &str) -> String {
    ext.strip_prefix('.').unwrap_or(ext).to_ascii_lowercase()
}

fn part_extension_key(part_name: &str) -> Option<String> {
    let file_name = match part_name.rsplit_once('/') {
        Some((_, file)) => file,
        None => part_name,
    };
    let (_, ext) = file_name.rsplit_once('.')?;
    if ext.is_empty() {
        return None;
    }
    Some(ext.to_ascii_lowercase())
}

fn unqualified_attr<'a>(elem: &'a RawXmlElement, local: &str) -> Option<&'a str> {
    elem.attributes
        .iter()
        .find(|attr| attr.namespace == XmlNamespace::None && attr.local_name.as_ref() == local)
        .map(|attr| attr.value.as_ref())
}

fn collect_records(
    elem: &RawXmlElement,
    defaults: &mut Vec<DefaultRecord>,
    overrides: &mut Vec<OverrideRecord>,
    order: &mut usize,
) -> Result<(), StoreError> {
    if elem.namespace == XmlNamespace::OpcContentTypes {
        match elem.local_name.as_ref() {
            "Default" => {
                if let (Some(extension), Some(content_type)) = (
                    unqualified_attr(elem, "Extension"),
                    unqualified_attr(elem, "ContentType"),
                ) {
                    if *order >= MAX_CONTENT_TYPE_RECORDS {
                        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                            format!(
                                "[Content_Types].xml record count exceeds {MAX_CONTENT_TYPE_RECORDS}"
                            ),
                        )));
                    }
                    defaults.push(DefaultRecord {
                        extension: extension.to_owned(),
                        content_type: content_type.to_owned(),
                        order: *order,
                    });
                    *order += 1;
                }
            }
            "Override" => {
                if let (Some(part_name), Some(content_type)) = (
                    unqualified_attr(elem, "PartName"),
                    unqualified_attr(elem, "ContentType"),
                ) {
                    if *order >= MAX_CONTENT_TYPE_RECORDS {
                        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
                            format!(
                                "[Content_Types].xml record count exceeds {MAX_CONTENT_TYPE_RECORDS}"
                            ),
                        )));
                    }
                    overrides.push(OverrideRecord {
                        part_name: part_name.to_owned(),
                        content_type: content_type.to_owned(),
                        order: *order,
                    });
                    *order += 1;
                }
            }
            _ => {}
        }
    }

    for child in &elem.children {
        if let RawXmlNode::Element(child_elem) = child {
            collect_records(child_elem, defaults, overrides, order)?;
        }
    }
    Ok(())
}

fn push_unreadable_warning(warnings: &mut WarningCollector, message: String) {
    warnings.push(ImportWarning {
        kind: ImportWarningKind::UnreadablePart,
        part: Some("[Content_Types].xml".to_owned()),
        message,
    });
}

fn index_defaults(
    defaults: &[DefaultRecord],
    by_extension: &mut BTreeMap<String, String>,
    ignored_extensions: &mut HashSet<String>,
    warnings: &mut WarningCollector,
) -> Result<(), StoreError> {
    let mut distinct_valid: HashMap<String, HashSet<&str>> = HashMap::new();
    for rec in defaults {
        let key = extension_key(&rec.extension);
        if key.is_empty() {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                message: "empty Extension attribute in [Content_Types].xml Default".to_owned(),
            });
        }
        if is_valid_mime(&rec.content_type) {
            distinct_valid
                .entry(key)
                .or_default()
                .insert(rec.content_type.as_str());
        }
    }

    for rec in defaults {
        let key = extension_key(&rec.extension);
        if !is_valid_mime(&rec.content_type) {
            ignored_extensions.insert(key);
            push_unreadable_warning(
                warnings,
                format!(
                    "ignored invalid MIME type `{}` for extension `{}`",
                    rec.content_type, rec.extension
                ),
            );
            continue;
        }
        if !is_conventional_mime(&rec.content_type) {
            push_unreadable_warning(
                warnings,
                format!(
                    "unconventional MIME type `{}` for extension `{}`",
                    rec.content_type, rec.extension
                ),
            );
            let distinct = distinct_valid.get(&key).map_or(0, HashSet::len);
            if distinct > 1 {
                ignored_extensions.insert(key);
                continue;
            }
        }
        if let Some(existing) = by_extension.get(&key)
            && existing != &rec.content_type
        {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                message: format!(
                    "conflicting Default content types for extension `{key}`: `{existing}` vs `{}`",
                    rec.content_type
                ),
            });
        }
        by_extension.insert(key, rec.content_type.clone());
    }
    Ok(())
}

fn index_overrides(
    overrides: &[OverrideRecord],
    by_override: &mut BTreeMap<String, String>,
    ignored_overrides: &mut HashSet<String>,
    warnings: &mut WarningCollector,
) -> Result<(), StoreError> {
    let mut distinct_valid: HashMap<String, HashSet<&str>> = HashMap::new();
    for rec in overrides {
        if is_valid_mime(&rec.content_type)
            && let Ok(part_id) = normalize_part_name(&rec.part_name)
        {
            distinct_valid
                .entry(part_name_key(part_id.as_str()))
                .or_default()
                .insert(rec.content_type.as_str());
        }
    }

    for rec in overrides {
        if !is_valid_mime(&rec.content_type) {
            if let Ok(part_id) = normalize_part_name(&rec.part_name) {
                ignored_overrides.insert(part_name_key(part_id.as_str()));
            }
            push_unreadable_warning(
                warnings,
                format!(
                    "ignored invalid MIME type `{}` for Override `{}`",
                    rec.content_type, rec.part_name
                ),
            );
            continue;
        }

        let part_id = match normalize_part_name(&rec.part_name) {
            Ok(id) => id,
            Err(err) => {
                if !is_conventional_mime(&rec.content_type) {
                    push_unreadable_warning(
                        warnings,
                        format!(
                            "ignored unconventional Override `{}` with invalid name",
                            rec.part_name
                        ),
                    );
                    continue;
                }
                return Err(err);
            }
        };
        let key = part_name_key(part_id.as_str());

        if !is_conventional_mime(&rec.content_type) {
            push_unreadable_warning(
                warnings,
                format!(
                    "unconventional MIME type `{}` for Override `{}`",
                    rec.content_type, rec.part_name
                ),
            );
            let distinct = distinct_valid.get(&key).map_or(0, HashSet::len);
            if distinct > 1 {
                ignored_overrides.insert(key);
                continue;
            }
        }
        if let Some(existing) = by_override.get(&key)
            && existing != &rec.content_type
        {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                message: format!(
                    "conflicting Override content types for `{key}`: `{existing}` vs `{}`",
                    rec.content_type
                ),
            });
        }
        by_override.insert(key, rec.content_type.clone());
    }
    Ok(())
}

/// Parses `[Content_Types].xml` bytes into a [`ContentTypeIndex`].
pub fn parse_content_types(
    bytes: &[u8],
    limits: &ResourceLimits,
    warnings: &mut WarningCollector,
) -> Result<ContentTypeIndex, StoreError> {
    let root = read_xml_bounded(bytes, limits)?;
    parse_content_types_xml(&root, warnings)
}

/// Parses a pre-parsed `[Content_Types].xml` root element into a [`ContentTypeIndex`].
pub fn parse_content_types_xml(
    root: &RawXmlElement,
    warnings: &mut WarningCollector,
) -> Result<ContentTypeIndex, StoreError> {
    if root.local_name.as_ref() != "Types" || root.namespace != XmlNamespace::OpcContentTypes {
        return Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidContentType,
            message:
                "[Content_Types].xml root element must be <Types> in OPC content-types namespace"
                    .to_owned(),
        });
    }

    let mut defaults = Vec::new();
    let mut overrides = Vec::new();
    let mut order = 0usize;
    collect_records(root, &mut defaults, &mut overrides, &mut order)?;

    let mut by_extension = BTreeMap::new();
    let mut by_override = BTreeMap::new();
    let mut ignored_extensions = HashSet::new();
    let mut ignored_overrides = HashSet::new();

    index_defaults(
        &defaults,
        &mut by_extension,
        &mut ignored_extensions,
        warnings,
    )?;
    index_overrides(
        &overrides,
        &mut by_override,
        &mut ignored_overrides,
        warnings,
    )?;

    Ok(ContentTypeIndex {
        defaults,
        overrides,
        by_extension,
        by_override,
        ignored_extensions,
        ignored_overrides,
    })
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{ImportWarningKind, PartId, ResourceLimits};

    use super::{
        CONTENT_TYPE_DOCUMENT_MACRO_MAIN, CONTENT_TYPE_DOCUMENT_MAIN,
        CONTENT_TYPE_TEMPLATE_MACRO_MAIN, CONTENT_TYPE_TEMPLATE_MAIN, PackageKind,
        is_conventional_mime, is_modeled_xml_content_type, is_modeled_xml_part, is_valid_mime,
        parse_content_types,
    };
    use crate::errors::{PackageInvariantCode, StoreError, WarningCollector};

    #[test]
    fn macro_package_kinds_and_helpers_preserve_macro_and_template_semantics() {
        assert_eq!(
            PackageKind::from_content_type(CONTENT_TYPE_DOCUMENT_MACRO_MAIN),
            Some(PackageKind::MacroDocument)
        );
        assert_eq!(
            PackageKind::from_content_type(CONTENT_TYPE_TEMPLATE_MACRO_MAIN),
            Some(PackageKind::MacroTemplate)
        );
        assert_eq!(
            PackageKind::MacroDocument.main_content_type(),
            CONTENT_TYPE_DOCUMENT_MACRO_MAIN
        );
        assert_eq!(
            PackageKind::MacroTemplate.main_content_type(),
            CONTENT_TYPE_TEMPLATE_MACRO_MAIN
        );
        assert!(PackageKind::Template.is_template());
        assert!(PackageKind::MacroTemplate.is_template());
        assert!(!PackageKind::Document.is_template());
        assert!(!PackageKind::MacroDocument.is_template());
        assert!(PackageKind::Document.is_document());
        assert!(PackageKind::MacroDocument.is_document());
        assert!(PackageKind::MacroDocument.is_macro_enabled());
        assert!(PackageKind::MacroTemplate.is_macro_enabled());
        assert!(!PackageKind::Document.is_macro_enabled());
        assert!(!PackageKind::Template.is_macro_enabled());
        assert_eq!(PackageKind::MacroDocument.as_macro_free(), PackageKind::Document);
        assert_eq!(PackageKind::MacroTemplate.as_macro_free(), PackageKind::Template);
        assert_eq!(PackageKind::MacroDocument.as_template(), PackageKind::MacroTemplate);
        assert_eq!(PackageKind::MacroTemplate.as_document(), PackageKind::MacroDocument);
    }

    #[test]
    fn distinguishes_docx_vs_dotx_and_classifies_modeled_xml_content_types() {
        assert_eq!(
            PackageKind::from_content_type(CONTENT_TYPE_DOCUMENT_MAIN),
            Some(PackageKind::Document)
        );
        assert_eq!(
            PackageKind::from_content_type(CONTENT_TYPE_TEMPLATE_MAIN),
            Some(PackageKind::Template)
        );
        assert!(is_modeled_xml_content_type(CONTENT_TYPE_DOCUMENT_MAIN));
        assert!(is_modeled_xml_content_type("application/xml"));
        assert!(!is_modeled_xml_content_type("image/svg+xml"));
        assert!(!is_modeled_xml_content_type("[Content_Types].xml"));
        assert!(!is_modeled_xml_part(
            "[Content_Types].xml",
            "application/xml"
        ));
        assert!(!is_modeled_xml_content_type("image/.svg+xml"));

        let xml = format!(
            "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
             <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
             <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
             <Override PartName=\"/word/document.xml\" ContentType=\"{CONTENT_TYPE_TEMPLATE_MAIN}\"/>\
             </Types>"
        );
        let mut warnings = WarningCollector::new(100);
        let idx = parse_content_types(xml.as_bytes(), &ResourceLimits::DEFAULT, &mut warnings)
            .expect("parse content types");
        assert!(warnings.is_empty());
        assert_eq!(
            idx.resolve("word/document.xml"),
            Some(CONTENT_TYPE_TEMPLATE_MAIN)
        );
        assert_eq!(
            idx.resolve("word/DOCUMENT.XML"),
            Some(CONTENT_TYPE_TEMPLATE_MAIN)
        );
        assert_eq!(
            idx.resolve("_rels/.rels"),
            Some("application/vnd.openxmlformats-package.relationships+xml")
        );
    }

    #[test]
    fn validates_mime_warns_on_non_required_unconventional_and_fails_on_required_parts() {
        assert!(is_valid_mime("application/xml; charset=utf-8"));
        assert!(is_valid_mime("image/.jpg"));
        assert!(!is_conventional_mime("image/.jpg"));
        assert!(!is_valid_mime("a/b;"));
        assert!(!is_valid_mime("text"));

        // Non-linear whitespace ReDoS guard: must return cleanly and fast.
        let crafted = format!("a/b;{}", " ".repeat(20_000));
        assert!(!is_valid_mime(&crafted));

        let xml = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
            <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
            <Default Extension="jpg" ContentType="image/.jpg"/>
            <Default Extension="bad" ContentType="not-a-mime"/>
            <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
            <Override PartName="/word/styles.xml" ContentType="broken/"/>
        </Types>"#;
        let mut warnings = WarningCollector::new(100);
        let idx = parse_content_types(xml.as_bytes(), &ResourceLimits::DEFAULT, &mut warnings)
            .expect("tolerant parse");
        let list = warnings.into_warnings();
        assert_eq!(list.len(), 3);
        assert!(
            list.iter()
                .all(|w| w.kind == ImportWarningKind::UnreadablePart)
        );

        let main = PartId::new("word/document.xml").unwrap();
        let rels = PartId::new("_rels/.rels").unwrap();
        let pic = PartId::new("word/media/photo.jpg").unwrap();
        let styles = PartId::new("word/styles.xml").unwrap();

        // Non-required unconventional image part is allowed after warning.
        assert!(
            idx.validate_required_parts(&main, std::slice::from_ref(&rels), &[])
                .is_ok()
        );
        assert_eq!(idx.resolve(pic.as_str()), Some("image/.jpg"));

        // Required XML target governed by broken MIME fails closed.
        assert!(matches!(
            idx.validate_required_parts(&main, std::slice::from_ref(&rels), &[styles]),
            Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                ..
            })
        ));

        // Required part with no matching Default or Override fails closed.
        let minimal_xml = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
            <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
        </Types>"#;
        let mut minimal_warnings = WarningCollector::new(10);
        let minimal_idx = parse_content_types(
            minimal_xml.as_bytes(),
            &ResourceLimits::DEFAULT,
            &mut minimal_warnings,
        )
        .expect("parse minimal content types");
        assert!(matches!(
            minimal_idx.validate_required_parts(&main, std::slice::from_ref(&rels), &[]),
            Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                ..
            })
        ));
        let no_ext_target = PartId::new("word/customNoExt").unwrap();
        assert!(matches!(
            minimal_idx.validate_required_parts(&main, &[], &[no_ext_target]),
            Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                ..
            })
        ));
    }

    #[test]
    fn rejects_conflicting_defaults_and_overrides() {
        let conflicting = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
            <Default Extension="xml" ContentType="application/xml"/>
            <Default Extension="XML" ContentType="text/xml"/>
        </Types>"#;
        let mut warnings = WarningCollector::new(10);
        assert!(matches!(
            parse_content_types(
                conflicting.as_bytes(),
                &ResourceLimits::DEFAULT,
                &mut warnings
            ),
            Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::InvalidContentType,
                ..
            })
        ));
    }

    #[test]
    fn remove_override_clears_and_reports_ignored_invalid_mime_overrides() {
        let ct = r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
            <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
            <Default Extension="xml" ContentType="application/xml"/>
            <Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>
            <Override PartName="/customXml/item1.bin" ContentType="notamime"/>
        </Types>"#;
        let mut warnings = WarningCollector::new(10);
        let mut idx =
            parse_content_types(ct.as_bytes(), &ResourceLimits::DEFAULT, &mut warnings).unwrap();
        assert!(!warnings.into_warnings().is_empty());
        assert_eq!(idx.resolve("customXml/item1.bin"), None);
        assert!(idx.remove_override("customXml/item1.bin"));
        assert!(!idx.remove_override("customXml/item1.bin"));
        assert!(
            !idx.overrides()
                .iter()
                .any(|o| o.part_name.eq_ignore_ascii_case("/customXml/item1.bin"))
        );
    }
}
