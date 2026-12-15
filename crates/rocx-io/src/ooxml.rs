//! Lossless `.docx`, `.dotx`, `.docm`, and `.dotm` OOXML codecs and Word template open semantics.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Cursor, Read as _};

use rocx_contracts::{
    EngineError, FidelityDiagnosticKind, FidelityDiagnostics, ImportWarning, ImportWarningKind,
    ResourceLimits,
};
use rocx_fonts::{
    DiscoveryMode, FontRegistry, FontResolveQuery, FontWeight, prepare_embedded_odttf,
};
use rocx_store::{
    EmbeddedFontAsset, EmbeddedFontSlot, OoxmlConformance, OoxmlElement, OoxmlNode, OoxmlPackage,
    PackageKind, XmlNamespace, convert_to_macro_template, convert_to_template, has_vba_macros,
    is_ole2_compound_binary, list_activex_parts, new_document_from_template,
    open_template_for_editing, parse_content_types, part_name_key, recompute_app_properties,
    set_main_document_content_type, strip_vba_macros, write_embedded_fonts_to_package,
};
use zip::ZipArchive;

use crate::{
    DocumentExporter, DocumentImporter, ExportArtifact, ExportContext, ExportOptions, FormatId,
    ImportOptions, ImportResult, IoError, OoxmlExportConformance, TemplateOpenMode,
};

const MAX_SNIFF_CONTENT_TYPES_BYTES: u64 = 1024 * 1024;
const MAX_SNIFF_ZIP_SCAN_ENTRIES: usize = 4096;

/// Lossless WordprocessingML document codec (`.docx`).
#[derive(Debug, Clone, Copy, Default)]
pub struct DocxCodec;

/// Lossless WordprocessingML template codec (`.dotx`).
#[derive(Debug, Clone, Copy, Default)]
pub struct DotxCodec;

/// Lossless inert macro-enabled WordprocessingML document codec (`.docm`).
#[derive(Debug, Clone, Copy, Default)]
pub struct DocmCodec;

/// Lossless inert macro-enabled WordprocessingML template codec (`.dotm`).
#[derive(Debug, Clone, Copy, Default)]
pub struct DotmCodec;

pub(crate) fn sniff_ooxml_zip_format(bytes: &[u8]) -> Option<FormatId> {
    if !bytes.starts_with(b"PK\x03\x04")
        || bytes.len() > ResourceLimits::DEFAULT.max_package_bytes
    {
        return None;
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes)).ok()?;
    let ct_index = find_content_types_entry_index(&mut archive)?;
    let mut entry = archive.by_index(ct_index).ok()?;
    if entry.size() > MAX_SNIFF_CONTENT_TYPES_BYTES {
        return None;
    }
    let mut buf = Vec::new();
    let read_cap = usize::try_from(MAX_SNIFF_CONTENT_TYPES_BYTES).ok()?;
    if (&mut entry)
        .take(MAX_SNIFF_CONTENT_TYPES_BYTES + 1)
        .read_to_end(&mut buf)
        .is_err()
        || buf.len() > read_cap
    {
        return None;
    }
    let limits = ResourceLimits {
        max_package_bytes: read_cap,
        max_part_bytes: read_cap,
        max_warnings: 0,
        ..ResourceLimits::DEFAULT
    };
    let mut warnings = rocx_store::WarningCollector::new(0);
    let idx = parse_content_types(&buf, &limits, &mut warnings).ok()?;
    for ct in idx
        .resolved_overrides()
        .values()
        .chain(idx.resolved_defaults().values())
    {
        if let Some(kind) = PackageKind::from_content_type(ct) {
            return Some(match kind {
                PackageKind::Document => FormatId::Docx,
                PackageKind::Template => FormatId::Dotx,
                PackageKind::MacroDocument => FormatId::Docm,
                PackageKind::MacroTemplate => FormatId::Dotm,
            });
        }
    }
    None
}

fn find_content_types_entry_index(archive: &mut ZipArchive<Cursor<&[u8]>>) -> Option<usize> {
    let limit = archive.len().min(MAX_SNIFF_ZIP_SCAN_ENTRIES);
    for idx in 0..limit {
        let entry = archive.by_index(idx).ok()?;
        if entry
            .name()
            .is_ok_and(|name| name.eq_ignore_ascii_case("[Content_Types].xml"))
        {
            return Some(idx);
        }
    }
    None
}

fn push_bounded_warning(
    warnings: &mut Vec<ImportWarning>,
    max_warnings: usize,
    warning: ImportWarning,
) {
    if warnings.len() < max_warnings {
        warnings.push(warning);
    }
}

fn find_vba_warning_part(package: &OoxmlPackage) -> Option<String> {
    for target in ["word/vbaproject.bin", "word/vbadata.xml"] {
        if let Some(id) = package
            .raw_parts()
            .keys()
            .chain(package.parts().keys())
            .find(|id| part_name_key(id.as_str()) == target)
        {
            return Some(id.as_str().to_owned());
        }
    }
    None
}

fn push_macro_inactive_warnings(
    package: &OoxmlPackage,
    warnings: &mut Vec<ImportWarning>,
    max_warnings: usize,
    opened_as_new_doc: bool,
) {
    let has_vba = has_vba_macros(package);
    let activex = list_activex_parts(package);

    if has_vba {
        let message = if opened_as_new_doc {
            "VBA macros from the .dotm template are inactive in Rocx and were omitted from the new document; no macro code is executed"
        } else {
            "VBA macros are inactive in Rocx and preserved as inert passthrough data without execution"
        };
        push_bounded_warning(
            warnings,
            max_warnings,
            ImportWarning {
                kind: ImportWarningKind::Loss,
                part: find_vba_warning_part(package),
                message: message.to_owned(),
            },
        );
    }

    if let Some(first_activex) = activex.first() {
        push_bounded_warning(
            warnings,
            max_warnings,
            ImportWarning {
                kind: ImportWarningKind::Loss,
                part: Some(first_activex.as_str().to_owned()),
                message: "ActiveX controls are inactive in Rocx and preserved as inert passthrough data without execution".to_owned(),
            },
        );
    }

    if !has_vba && activex.is_empty() {
        push_bounded_warning(
            warnings,
            max_warnings,
            ImportWarning {
                kind: ImportWarningKind::Loss,
                part: Some(package.main_part_id().as_str().to_owned()),
                message: "Macro-enabled package opened with macros inactive; no macro code is executed".to_owned(),
            },
        );
    }
}

fn resolve_ooxml_import_bytes<'a>(
    bytes: &'a [u8],
    opts: &ImportOptions,
) -> Result<Cow<'a, [u8]>, IoError> {
    opts.cancel.check()?;

    if bytes.len() > opts.limits.max_package_bytes {
        return Err(IoError::LimitExceeded(format!(
            "package input size {} bytes exceeds max_package_bytes {}",
            bytes.len(),
            opts.limits.max_package_bytes
        )));
    }

    let crypto = opts
        .security_providers
        .as_ref()
        .map(|providers| providers.crypto());
    let is_encrypted = is_ole2_compound_binary(bytes)
        || crypto.is_some_and(|provider| provider.is_encrypted_container(bytes));
    if !is_encrypted {
        return Ok(Cow::Borrowed(bytes));
    }

    let Some(provider) = crypto.filter(|provider| provider.is_supported()) else {
        return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
    };
    let Some(credential) = opts.password.as_ref() else {
        return Err(IoError::Engine(EngineError::SecurityViolation(
            "password required to decrypt encrypted document".to_owned(),
        )));
    };
    let decrypted = provider.decrypt_package(bytes, credential, &opts.limits)?;
    if decrypted.len() > opts.limits.max_package_bytes {
        return Err(IoError::LimitExceeded(format!(
            "decrypted package size {} bytes exceeds max_package_bytes {}",
            decrypted.len(),
            opts.limits.max_package_bytes
        )));
    }
    Ok(Cow::Owned(decrypted))
}

const MAX_FONT_SCAN_DEPTH: usize = 64;
const MAX_EMBED_FACES_PER_EXPORT: usize = 64;

fn prepare_ooxml_export_package<'a>(
    ctx: &'a ExportContext<'_>,
    opts: &ExportOptions,
) -> Result<Cow<'a, OoxmlPackage>, IoError> {
    let needs_strip = opts.strip_digital_signatures && ctx.package.has_digital_signatures();
    if !needs_strip && !opts.embed_fonts && !opts.recompute_app_properties {
        return Ok(Cow::Borrowed(ctx.package));
    }

    let mut cloned = ctx.package.clone();
    if needs_strip {
        let _ = cloned.strip_digital_signatures();
    }
    if opts.embed_fonts {
        embed_used_fonts_into_package(&mut cloned, ctx.fonts, opts.limits.max_package_bytes)?;
    }
    if opts.recompute_app_properties {
        let page_override = ctx
            .layout
            .and_then(|l| u32::try_from(l.pages.len()).ok())
            .filter(|&n| n > 0);
        recompute_app_properties(&mut cloned, page_override, None)
            .map_err(|err| IoError::InvalidInput(err.to_string()))?;
    }
    Ok(Cow::Owned(cloned))
}

fn default_document_font_family(pkg: &OoxmlPackage) -> String {
    let Some(styles_id) = rocx_store::styles_part_id(pkg) else {
        return "Calibri".to_owned();
    };
    let Some(styles_part) = pkg.part(&styles_id) else {
        return "Calibri".to_owned();
    };
    for child in &styles_part.root.children {
        let Some(ce) = child.as_element() else {
            continue;
        };
        if !ce.is_wml("docDefaults") {
            continue;
        }
        if let Some(fam) = find_rfonts_ascii_recursive(ce, 0) {
            return fam;
        }
    }
    "Calibri".to_owned()
}

fn find_rfonts_ascii_recursive(elem: &OoxmlElement, depth: usize) -> Option<String> {
    if depth >= MAX_FONT_SCAN_DEPTH {
        return None;
    }
    if elem.is_wml("rFonts") {
        for attr in ["ascii", "hAnsi", "cs", "eastAsia"] {
            if let Some(val) = elem.attr(&XmlNamespace::Wml, attr)
                && !val.trim().is_empty()
            {
                return Some(val.trim().to_owned());
            }
        }
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element()
            && let Some(found) = find_rfonts_ascii_recursive(ce, depth + 1)
        {
            return Some(found);
        }
    }
    None
}

type FontUsageKey = (String, bool, bool);

fn collect_font_usage_in_element(
    elem: &OoxmlElement,
    default_family: &str,
    depth: usize,
    usage: &mut BTreeMap<FontUsageKey, BTreeSet<char>>,
) {
    if depth >= MAX_FONT_SCAN_DEPTH {
        return;
    }
    if elem.is_wml("r") {
        let (family, bold, italic) = inspect_run_font_style(elem, default_family);
        let entry = usage.entry((family, bold, italic)).or_default();
        collect_run_text_chars(elem, depth + 1, entry);
        return;
    }
    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_font_usage_in_element(ce, default_family, depth + 1, usage);
        }
    }
}

fn inspect_run_font_style(run: &OoxmlElement, default_family: &str) -> FontUsageKey {
    let mut family = default_family.to_owned();
    let mut bold = false;
    let mut italic = false;
    for ch in &run.children {
        let Some(rpr) = ch.as_element().filter(|e| e.is_wml("rPr")) else {
            continue;
        };
        if let Some(fam) = find_rfonts_ascii_recursive(rpr, 0) {
            family = fam;
        }
        for prop in &rpr.children {
            let Some(pe) = prop.as_element() else {
                continue;
            };
            if pe.is_wml("b") {
                bold = wml_toggle_is_on(pe);
            } else if pe.is_wml("i") {
                italic = wml_toggle_is_on(pe);
            }
        }
    }
    (family, bold, italic)
}

fn wml_toggle_is_on(elem: &OoxmlElement) -> bool {
    let raw = elem.attr(&XmlNamespace::Wml, "val").unwrap_or("1").trim();
    !matches!(raw, "0" | "false" | "off" | "FALSE" | "OFF")
}

fn collect_run_text_chars(elem: &OoxmlElement, depth: usize, out: &mut BTreeSet<char>) {
    if depth >= MAX_FONT_SCAN_DEPTH {
        return;
    }
    for ch in &elem.children {
        match ch {
            OoxmlNode::Text(t) if elem.is_wml("t") || elem.is_wml("delText") => {
                out.extend(t.value.chars());
            }
            OoxmlNode::Element(ce) => collect_run_text_chars(ce, depth + 1, out),
            OoxmlNode::Text(_) => {}
        }
    }
}

fn font_slot_for(bold: bool, italic: bool) -> EmbeddedFontSlot {
    match (bold, italic) {
        (false, false) => EmbeddedFontSlot::Regular,
        (true, false) => EmbeddedFontSlot::Bold,
        (false, true) => EmbeddedFontSlot::Italic,
        (true, true) => EmbeddedFontSlot::BoldItalic,
    }
}

fn embed_used_fonts_into_package(
    pkg: &mut OoxmlPackage,
    external_fonts: Option<&FontRegistry>,
    max_package_bytes: usize,
) -> Result<(), IoError> {
    let default_family = default_document_font_family(pkg);
    let mut usage: BTreeMap<FontUsageKey, BTreeSet<char>> = BTreeMap::new();
    for part in pkg.parts().values() {
        let local = part.root.local_name.as_ref();
        if matches!(local, "document" | "hdr" | "ftr" | "footnotes" | "endnotes") {
            collect_font_usage_in_element(&part.root, &default_family, 0, &mut usage);
        }
    }
    if usage.is_empty() {
        return Ok(());
    }

    let owned_fallback;
    let registry = match external_fonts {
        Some(reg) => reg,
        None => {
            owned_fallback = FontRegistry::new(DiscoveryMode::BundledOnly);
            &owned_fallback
        }
    };

    let existing_raw_bytes: usize = pkg
        .raw_parts()
        .values()
        .fold(0usize, |acc, bytes| acc.saturating_add(bytes.len()));
    let mut cumulative_font_bytes = existing_raw_bytes;
    let mut assets: Vec<EmbeddedFontAsset> = Vec::new();
    let mut seen_slots: BTreeSet<(String, bool, bool)> = BTreeSet::new();
    for ((family, bold, italic), used_chars) in usage {
        if assets.len() >= MAX_EMBED_FACES_PER_EXPORT {
            break;
        }
        if !seen_slots.insert((family.to_ascii_lowercase(), bold, italic)) {
            continue;
        }
        let slot = font_slot_for(bold, italic);
        let query = FontResolveQuery {
            family: &family,
            weight: if bold {
                FontWeight::BOLD
            } else {
                FontWeight::NORMAL
            },
            italic,
            fallback_chain: &[],
        };
        let Some(resolved) = registry.resolve(&query) else {
            continue;
        };
        let Some((sfnt_bytes, face_index)) = registry.face_data(resolved.key) else {
            continue;
        };
        let Some(prepared) = prepare_embedded_odttf(
            &family,
            bold,
            italic,
            sfnt_bytes.as_slice(),
            face_index,
            &used_chars,
        )
        .map_err(|err| IoError::Engine(err.into()))?
        else {
            continue;
        };
        cumulative_font_bytes = cumulative_font_bytes.saturating_add(prepared.odttf_bytes.len());
        if cumulative_font_bytes > max_package_bytes {
            return Err(IoError::LimitExceeded(format!(
                "embedded font payload ({cumulative_font_bytes} bytes) exceeds max_package_bytes ({max_package_bytes})"
            )));
        }
        assets.push(EmbeddedFontAsset {
            family,
            slot,
            font_key_guid: Some(prepared.font_key_guid),
            subsetted: prepared.subsetted,
            bytes: prepared.odttf_bytes,
        });
    }

    write_embedded_fonts_to_package(pkg, &assets)?;
    Ok(())
}

fn resolve_export_conformance(
    package: &OoxmlPackage,
    selector: OoxmlExportConformance,
) -> OoxmlConformance {
    match selector {
        OoxmlExportConformance::Preserve => package.conformance(),
        OoxmlExportConformance::Transitional => OoxmlConformance::Transitional,
        OoxmlExportConformance::Strict => OoxmlConformance::Strict,
    }
}

fn finalize_ooxml_export(
    mut bytes: Vec<u8>,
    warnings: Vec<ImportWarning>,
    format: FormatId,
    opts: &ExportOptions,
) -> Result<ExportArtifact, IoError> {
    opts.cancel.check()?;

    if let Some(credential) = opts.password.as_ref() {
        let Some(provider) = opts
            .security_providers
            .as_ref()
            .map(|providers| providers.crypto())
            .filter(|provider| provider.is_supported())
        else {
            return Err(IoError::Engine(EngineError::EncryptedDocumentUnsupported));
        };
        bytes = provider.encrypt_package(&bytes, credential, &opts.limits)?;
    }

    if bytes.len() > opts.limits.max_package_bytes {
        return Err(IoError::LimitExceeded(format!(
            "exported package size {} bytes exceeds max_package_bytes {}",
            bytes.len(),
            opts.limits.max_package_bytes
        )));
    }

    let mut diagnostics = FidelityDiagnostics::new();
    for warning in &warnings {
        if warning.kind == ImportWarningKind::Loss {
            let code = if warning.message.contains("ISO 8601") {
                "strict_invalid_datetime"
            } else {
                "strict_legacy_attribute_dropped"
            };
            diagnostics.record(FidelityDiagnosticKind::UnsupportedXmlElement, code);
        }
    }

    Ok(ExportArtifact {
        bytes,
        format,
        warnings,
        diagnostics,
        sidecar_media: Vec::new(),
    })
}

impl DocumentImporter for DocxCodec {
    fn format(&self) -> FormatId {
        FormatId::Docx
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        let package_bytes = resolve_ooxml_import_bytes(bytes, opts)?;
        let (mut package, mut warnings) = OoxmlPackage::from_bytes(&package_bytes, &opts.limits)?;
        opts.cancel.check()?;

        if package.package_kind() == PackageKind::Template {
            // Word and LibreOffice open `.docx` files whose `[Content_Types].xml` declares
            // `template.main+xml` as regular documents; normalize to Document so save stays valid.
            set_main_document_content_type(&mut package, PackageKind::Document)?;
            if warnings.len() < opts.limits.max_warnings {
                warnings.push(ImportWarning {
                    kind: ImportWarningKind::Repair,
                    part: Some(package.main_part_id().as_str().to_owned()),
                    message: "normalized template main content type to Word document (.docx)"
                        .to_owned(),
                });
            }
        } else if package.package_kind() != PackageKind::Document {
            return Err(IoError::InvalidInput(format!(
                "expected Word document (.docx) package, found {:?}",
                package.package_kind()
            )));
        }

        Ok(ImportResult {
            package,
            format: FormatId::Docx,
            warnings,
            lossy_source: false,
        })
    }
}

impl DocumentExporter for DocxCodec {
    fn format(&self) -> FormatId {
        FormatId::Docx
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        opts.cancel.check()?;

        let pkg = prepare_ooxml_export_package(ctx, opts)?;
        let target_conformance = resolve_export_conformance(&pkg, opts.ooxml_conformance);
        let (bytes, warnings) =
            if pkg.package_kind() == PackageKind::Document && !has_vba_macros(&pkg) {
                pkg.to_bytes_with_conformance(target_conformance, opts.limits.max_warnings)?
            } else {
                let mut cloned = pkg.into_owned();
                let _ = strip_vba_macros(&mut cloned)?;
                set_main_document_content_type(&mut cloned, PackageKind::Document)?;
                cloned.to_bytes_with_conformance(target_conformance, opts.limits.max_warnings)?
            };

        finalize_ooxml_export(bytes, warnings, FormatId::Docx, opts)
    }
}

impl DocumentImporter for DotxCodec {
    fn format(&self) -> FormatId {
        FormatId::Dotx
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        let package_bytes = resolve_ooxml_import_bytes(bytes, opts)?;
        let (template, warnings) = open_template_for_editing(&package_bytes, &opts.limits)?;
        opts.cancel.check()?;

        if template.package_kind() != PackageKind::Template {
            return Err(IoError::InvalidInput(format!(
                "expected Word template (.dotx) package, found {:?}",
                template.package_kind()
            )));
        }

        let package = match opts.template_open_mode {
            TemplateOpenMode::OpenAsNewDocument => new_document_from_template(
                &template,
                opts.source_path.as_deref(),
                opts.is_global_normal,
            )?,
            TemplateOpenMode::EditTemplate => template,
        };

        Ok(ImportResult {
            package,
            format: FormatId::Dotx,
            warnings,
            lossy_source: false,
        })
    }
}

impl DocumentExporter for DotxCodec {
    fn format(&self) -> FormatId {
        FormatId::Dotx
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        opts.cancel.check()?;
        let pkg = prepare_ooxml_export_package(ctx, opts)?;
        let target_conformance = resolve_export_conformance(&pkg, opts.ooxml_conformance);
        let template = convert_to_template(&pkg)?;
        let (bytes, warnings) =
            template.to_bytes_with_conformance(target_conformance, opts.limits.max_warnings)?;
        finalize_ooxml_export(bytes, warnings, FormatId::Dotx, opts)
    }
}

impl DocumentImporter for DocmCodec {
    fn format(&self) -> FormatId {
        FormatId::Docm
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        let package_bytes = resolve_ooxml_import_bytes(bytes, opts)?;
        let (mut package, mut warnings) = OoxmlPackage::from_bytes(&package_bytes, &opts.limits)?;
        opts.cancel.check()?;

        match package.package_kind() {
            PackageKind::MacroDocument => {}
            PackageKind::MacroTemplate => {
                set_main_document_content_type(&mut package, PackageKind::MacroDocument)?;
                push_bounded_warning(
                    &mut warnings,
                    opts.limits.max_warnings,
                    ImportWarning {
                        kind: ImportWarningKind::Repair,
                        part: Some(package.main_part_id().as_str().to_owned()),
                        message: "normalized macro-enabled template main content type to Word macro-enabled document (.docm)".to_owned(),
                    },
                );
            }
            PackageKind::Document | PackageKind::Template if has_vba_macros(&package) => {
                set_main_document_content_type(&mut package, PackageKind::MacroDocument)?;
                push_bounded_warning(
                    &mut warnings,
                    opts.limits.max_warnings,
                    ImportWarning {
                        kind: ImportWarningKind::Repair,
                        part: Some(package.main_part_id().as_str().to_owned()),
                        message: "normalized main content type to Word macro-enabled document (.docm)".to_owned(),
                    },
                );
            }
            other => {
                return Err(IoError::InvalidInput(format!(
                    "expected macro-enabled Word document (.docm) package, found {other:?}"
                )));
            }
        }

        push_macro_inactive_warnings(&package, &mut warnings, opts.limits.max_warnings, false);

        Ok(ImportResult {
            package,
            format: FormatId::Docm,
            warnings,
            lossy_source: false,
        })
    }
}

impl DocumentExporter for DocmCodec {
    fn format(&self) -> FormatId {
        FormatId::Docm
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        opts.cancel.check()?;

        let pkg = prepare_ooxml_export_package(ctx, opts)?;
        let target_conformance = resolve_export_conformance(&pkg, opts.ooxml_conformance);
        let (bytes, warnings) = if pkg.package_kind() == PackageKind::MacroDocument {
            pkg.to_bytes_with_conformance(target_conformance, opts.limits.max_warnings)?
        } else {
            let mut cloned = pkg.into_owned();
            set_main_document_content_type(&mut cloned, PackageKind::MacroDocument)?;
            cloned.to_bytes_with_conformance(target_conformance, opts.limits.max_warnings)?
        };

        finalize_ooxml_export(bytes, warnings, FormatId::Docm, opts)
    }
}

impl DocumentImporter for DotmCodec {
    fn format(&self) -> FormatId {
        FormatId::Dotm
    }

    fn import(&self, bytes: &[u8], opts: &ImportOptions) -> Result<ImportResult, IoError> {
        let package_bytes = resolve_ooxml_import_bytes(bytes, opts)?;
        let (mut template, mut warnings) = open_template_for_editing(&package_bytes, &opts.limits)?;
        opts.cancel.check()?;

        if template.package_kind() != PackageKind::MacroTemplate {
            if has_vba_macros(&template) {
                set_main_document_content_type(&mut template, PackageKind::MacroTemplate)?;
                push_bounded_warning(
                    &mut warnings,
                    opts.limits.max_warnings,
                    ImportWarning {
                        kind: ImportWarningKind::Repair,
                        part: Some(template.main_part_id().as_str().to_owned()),
                        message: "normalized main content type to Word macro-enabled template (.dotm)".to_owned(),
                    },
                );
            } else {
                return Err(IoError::InvalidInput(format!(
                    "expected macro-enabled Word template (.dotm) package, found {:?}",
                    template.package_kind()
                )));
            }
        }

        let opened_as_new = matches!(opts.template_open_mode, TemplateOpenMode::OpenAsNewDocument);
        push_macro_inactive_warnings(&template, &mut warnings, opts.limits.max_warnings, opened_as_new);

        let package = match opts.template_open_mode {
            TemplateOpenMode::OpenAsNewDocument => new_document_from_template(
                &template,
                opts.source_path.as_deref(),
                opts.is_global_normal,
            )?,
            TemplateOpenMode::EditTemplate => template,
        };

        Ok(ImportResult {
            package,
            format: FormatId::Dotm,
            warnings,
            lossy_source: false,
        })
    }
}

impl DocumentExporter for DotmCodec {
    fn format(&self) -> FormatId {
        FormatId::Dotm
    }

    fn export(
        &self,
        ctx: &ExportContext<'_>,
        opts: &ExportOptions,
    ) -> Result<ExportArtifact, IoError> {
        opts.cancel.check()?;
        let pkg = prepare_ooxml_export_package(ctx, opts)?;
        let target_conformance = resolve_export_conformance(&pkg, opts.ooxml_conformance);
        let template = convert_to_macro_template(&pkg)?;
        let (bytes, warnings) =
            template.to_bytes_with_conformance(target_conformance, opts.limits.max_warnings)?;
        finalize_ooxml_export(bytes, warnings, FormatId::Dotm, opts)
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use rocx_contracts::{EngineError, ImportWarningKind, PartId, ResourceLimits};
    use rocx_store::{
        HeaderFooterKind, HeaderFooterType, LifecycleOp, NoteKind, OoxmlNode, OoxmlPackage,
        OoxmlProperty, PackageKind, REL_TYPE_ATTACHED_TEMPLATE, StoryScope, StyleDefinition,
        StyleKind, StyleOp, TransactionOptions, TreeDocOp, TreePackageStore,
        canonical_ooxml_fingerprint, diff_semantic_digests, ensure_raw_part,
        inspect_attached_template, semantic_digest, settings_part_id,
    };

    use super::{DocmCodec, DocxCodec, DotmCodec, DotxCodec};
    use crate::{
        CancellationToken, CodecCapabilities, DocumentExporter, DocumentImporter, ExportContext,
        ExportOptions, FormatId, FormatRegistry, ImportOptions, IoError, OoxmlExportConformance,
        TemplateOpenMode,
    };

    const TINY_PNG_BYTES: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    const OLE2_HEADER: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, 0x00, 0x00];

    fn export_ctx(package: &OoxmlPackage) -> ExportContext<'_> {
        ExportContext {
            package,
            layout: None,
            fonts: None,
        }
    }

    fn build_multipart_package(kind: PackageKind) -> OoxmlPackage {
        let base = match kind {
            PackageKind::Document => OoxmlPackage::new_blank(),
            PackageKind::Template => OoxmlPackage::new_blank_template(),
            PackageKind::MacroDocument => OoxmlPackage::new_blank_macro_document(),
            PackageKind::MacroTemplate => OoxmlPackage::new_blank_macro_template(),
        };
        let mut store = TreePackageStore::new(base);
        let p0 = store.body().index().paragraphs()[0];

        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Multi-part body paragraph".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert body text");

        let mut custom_style = StyleDefinition::new(StyleKind::Paragraph, "Callout", "Callout");
        custom_style.based_on = Some("Normal".to_owned());
        custom_style.r_pr = vec![
            OoxmlProperty::flag("b"),
            OoxmlProperty::val("color", "1F4E79"),
        ];
        store
            .apply_style_op(StyleOp::CreateStyle(custom_style))
            .expect("create style");

        let hf_change = store
            .apply_lifecycle_op(
                &LifecycleOp::CreateHeaderFooter {
                    section_index: 0,
                    kind: HeaderFooterKind::Header,
                    hf_type: HeaderFooterType::Default,
                },
                TransactionOptions::interactive(),
            )
            .expect("create header");
        let header_scope = hf_change.story.expect("header scope");
        let header_p0 = store
            .story_store(header_scope.clone())
            .expect("open header story")
            .index()
            .paragraphs()[0];
        store
            .transact_story(
                header_scope,
                [TreeDocOp::InsertText {
                    paragraph_id: header_p0,
                    offset: 0,
                    text: "Header Banner".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("edit header text");

        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertNote {
                    note_kind: NoteKind::Footnote,
                    paragraph_id: p0,
                    offset: 5,
                    text: "Footnote detail".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert footnote");

        let mut pkg = store.snapshot();
        let media_id = PartId::new("word/media/tiny.png").expect("valid media part id");
        ensure_raw_part(&mut pkg, media_id, "image/png", TINY_PNG_BYTES.to_vec())
            .expect("attach raw png part");
        pkg
    }

    fn has_attached_template_element(pkg: &OoxmlPackage) -> bool {
        let Some(settings_id) = settings_part_id(pkg) else {
            return false;
        };
        let Some(settings_part) = pkg.part(&settings_id) else {
            return false;
        };
        settings_part
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|elem| elem.is_wml("attachedTemplate"))
    }

    #[test]
    fn docx_codec_roundtrips_d9_fingerprint_and_semantic_digest() {
        let pkg = build_multipart_package(PackageKind::Document);
        let ctx = export_ctx(&pkg);
        let artifact = DocumentExporter::export(&DocxCodec, &ctx, &ExportOptions::default())
            .expect("export docx");
        assert_eq!(artifact.format, FormatId::Docx);
        assert!(artifact.warnings.is_empty());
        assert!(artifact.sidecar_media.is_empty());

        let imported =
            DocumentImporter::import(&DocxCodec, &artifact.bytes, &ImportOptions::default())
                .expect("import docx");
        assert_eq!(imported.format, FormatId::Docx);
        assert!(!imported.lossy_source);
        assert!(imported.warnings.is_empty());
        assert_eq!(imported.package.package_kind(), PackageKind::Document);

        assert_eq!(
            pkg.parts().keys().collect::<Vec<_>>(),
            imported.package.parts().keys().collect::<Vec<_>>()
        );
        for (part_id, part) in pkg.parts() {
            let reopened_part = imported
                .package
                .part(part_id)
                .expect("reopened package missing modeled part");
            assert_eq!(
                canonical_ooxml_fingerprint(part),
                canonical_ooxml_fingerprint(reopened_part),
                "D9 fingerprint mismatch for {}",
                part_id.as_str()
            );
        }
        assert!(
            diff_semantic_digests(&semantic_digest(&pkg), &semantic_digest(&imported.package))
                .is_empty()
        );
        assert_eq!(pkg.raw_parts(), imported.package.raw_parts());
    }

    #[test]
    fn dotx_open_as_new_vs_edit_template_semantics() {
        let tpl = build_multipart_package(PackageKind::Template);
        let ctx = export_ctx(&tpl);
        let artifact = DocumentExporter::export(&DotxCodec, &ctx, &ExportOptions::default())
            .expect("export dotx");
        assert_eq!(artifact.format, FormatId::Dotx);

        let trusted_dir = if cfg!(windows) {
            Path::new(r"C:\Templates")
        } else {
            Path::new("/tmp/Templates")
        };
        let template_path = trusted_dir.join("Corp Memo.dotx");

        let open_new_opts = ImportOptions {
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            source_path: Some(template_path.clone()),
            is_global_normal: false,
            ..ImportOptions::default()
        };
        let as_new = DocumentImporter::import(&DotxCodec, &artifact.bytes, &open_new_opts)
            .expect("open dotx as new document");
        assert_eq!(as_new.format, FormatId::Dotx);
        assert!(!as_new.lossy_source);
        assert_eq!(as_new.package.package_kind(), PackageKind::Document);
        assert!(has_attached_template_element(&as_new.package));
        let status = inspect_attached_template(&as_new.package, trusted_dir)
            .expect("attached template metadata present");
        assert!(status.raw_target.starts_with("file:///"));
        assert!(status.raw_target.contains("Corp%20Memo.dotx"));

        let global_normal_opts = ImportOptions {
            template_open_mode: TemplateOpenMode::OpenAsNewDocument,
            source_path: Some(template_path),
            is_global_normal: true,
            ..ImportOptions::default()
        };
        let from_normal =
            DocumentImporter::import(&DotxCodec, &artifact.bytes, &global_normal_opts)
                .expect("open global Normal.dotx as new document");
        assert_eq!(from_normal.format, FormatId::Dotx);
        assert!(!from_normal.lossy_source);
        assert_eq!(from_normal.package.package_kind(), PackageKind::Document);
        assert!(!has_attached_template_element(&from_normal.package));

        let edit_opts = ImportOptions {
            template_open_mode: TemplateOpenMode::EditTemplate,
            ..ImportOptions::default()
        };
        let as_edit = DocumentImporter::import(&DotxCodec, &artifact.bytes, &edit_opts)
            .expect("open dotx for editing");
        assert_eq!(as_edit.format, FormatId::Dotx);
        assert!(!as_edit.lossy_source);
        assert_eq!(as_edit.package.package_kind(), PackageKind::Template);
    }

    #[test]
    fn ole2_encrypted_container_rejected_with_encrypted_error() {
        let opts = ImportOptions::default();

        let docx_err = DocumentImporter::import(&DocxCodec, OLE2_HEADER, &opts)
            .expect_err("OLE2 docx must fail");
        assert!(docx_err.is_encrypted_document());
        assert_eq!(
            docx_err,
            IoError::Engine(EngineError::EncryptedDocumentUnsupported)
        );

        let dotx_err = DocumentImporter::import(&DotxCodec, OLE2_HEADER, &opts)
            .expect_err("OLE2 dotx must fail");
        assert!(dotx_err.is_encrypted_document());
        assert_eq!(
            dotx_err,
            IoError::Engine(EngineError::EncryptedDocumentUnsupported)
        );

        let registry = FormatRegistry::with_builtin_codecs();
        for ext in ["docx", "dotx"] {
            let err = registry
                .import_with_auto_detect(OLE2_HEADER, Some(ext), None, &opts)
                .expect_err("registry must reject OLE2 container");
            assert!(err.is_encrypted_document());
        }
    }

    #[test]
    fn dotx_exporter_strips_attached_template_and_sets_template_content_type() {
        let tpl = OoxmlPackage::new_blank_template();
        let tpl_bytes = tpl.to_bytes().expect("serialize template");
        let source_path = if cfg!(windows) {
            Path::new(r"C:\Templates\Attached.dotx").to_path_buf()
        } else {
            Path::new("/tmp/Templates/Attached.dotx").to_path_buf()
        };
        let doc_from_tpl = DocumentImporter::import(
            &DotxCodec,
            &tpl_bytes,
            &ImportOptions {
                template_open_mode: TemplateOpenMode::OpenAsNewDocument,
                source_path: Some(source_path),
                is_global_normal: false,
                ..ImportOptions::default()
            },
        )
        .expect("create doc with attachedTemplate")
        .package;
        assert_eq!(doc_from_tpl.package_kind(), PackageKind::Document);
        assert!(has_attached_template_element(&doc_from_tpl));

        let ctx = export_ctx(&doc_from_tpl);
        let exported = DocumentExporter::export(&DotxCodec, &ctx, &ExportOptions::default())
            .expect("export doc as dotx");
        assert_eq!(exported.format, FormatId::Dotx);

        let reopened = DocumentImporter::import(
            &DotxCodec,
            &exported.bytes,
            &ImportOptions {
                template_open_mode: TemplateOpenMode::EditTemplate,
                ..ImportOptions::default()
            },
        )
        .expect("reopen exported dotx");
        assert_eq!(reopened.package.package_kind(), PackageKind::Template);
        assert!(!has_attached_template_element(&reopened.package));
        assert!(
            reopened
                .package
                .relationships()
                .external_targets()
                .iter()
                .all(|rel| rel.rel_type != REL_TYPE_ATTACHED_TEMPLATE)
        );
        reopened
            .package
            .validate_invariants()
            .expect("valid template invariants");
    }

    #[test]
    fn docx_normalizes_template_content_type_while_dotx_rejects_document() {
        let tpl = build_multipart_package(PackageKind::Template);
        let tpl_bytes = tpl.to_bytes().expect("serialize template");
        let docx_from_tpl =
            DocumentImporter::import(&DocxCodec, &tpl_bytes, &ImportOptions::default())
                .expect("DocxCodec normalizes template.main+xml to Document");
        assert_eq!(docx_from_tpl.package.package_kind(), PackageKind::Document);
        assert_eq!(docx_from_tpl.warnings.len(), 1);
        assert_eq!(docx_from_tpl.warnings[0].kind, ImportWarningKind::Repair);
        assert!(
            diff_semantic_digests(
                &semantic_digest(&tpl),
                &semantic_digest(&docx_from_tpl.package)
            )
            .is_empty()
        );
        let zero_warn_import = DocumentImporter::import(
            &DocxCodec,
            &tpl_bytes,
            &ImportOptions {
                limits: ResourceLimits {
                    max_warnings: 0,
                    ..ResourceLimits::DEFAULT
                },
                ..ImportOptions::default()
            },
        )
        .expect("DocxCodec respects max_warnings=0 when normalizing template");
        assert!(zero_warn_import.warnings.is_empty());

        let doc = build_multipart_package(PackageKind::Document);
        let doc_bytes = doc.to_bytes().expect("serialize document");
        let dotx_err = DocumentImporter::import(&DotxCodec, &doc_bytes, &ImportOptions::default())
            .expect_err("DotxCodec must reject mislabeled Document package");
        assert!(matches!(dotx_err, IoError::Store(_)));

        // Docx exporter given a Template exports a cloned package with Document content type.
        let ctx = export_ctx(&tpl);
        let exported = DocumentExporter::export(&DocxCodec, &ctx, &ExportOptions::default())
            .expect("DocxCodec exports template clone as Document");
        assert_eq!(exported.format, FormatId::Docx);
        assert_eq!(tpl.package_kind(), PackageKind::Template);

        let reopened =
            DocumentImporter::import(&DocxCodec, &exported.bytes, &ImportOptions::default())
                .expect("reopen template exported as docx");
        assert_eq!(reopened.package.package_kind(), PackageKind::Document);
        assert!(reopened.warnings.is_empty());
        assert!(
            diff_semantic_digests(&semantic_digest(&tpl), &semantic_digest(&reopened.package))
                .is_empty()
        );
    }

    #[test]
    fn ooxml_codecs_enforce_cancellation_limits_and_builtin_registry_wiring() {
        let registry = FormatRegistry::with_builtin_codecs();
        let expected_caps = CodecCapabilities {
            can_import: true,
            can_export: true,
            lossy_import: false,
            lossy_export: false,
        };
        assert_eq!(registry.capabilities(&FormatId::Docx), expected_caps);
        assert_eq!(registry.capabilities(&FormatId::Dotx), expected_caps);

        let doc = OoxmlPackage::new_blank();
        let doc_bytes = registry
            .export_bytes(
                &FormatId::Docx,
                &export_ctx(&doc),
                &ExportOptions::default(),
            )
            .expect("registry docx export")
            .bytes;
        let auto_doc = registry
            .import_with_auto_detect(&doc_bytes, None, None, &ImportOptions::default())
            .expect("registry auto-detect docx");
        assert_eq!(auto_doc.format, FormatId::Docx);
        assert_eq!(auto_doc.package.package_kind(), PackageKind::Document);

        let tpl = OoxmlPackage::new_blank_template();
        let tpl_bytes = registry
            .export_bytes(
                &FormatId::Dotx,
                &export_ctx(&tpl),
                &ExportOptions::default(),
            )
            .expect("registry dotx export")
            .bytes;
        let auto_tpl = registry
            .import_with_auto_detect(&tpl_bytes, Some("dotx"), None, &ImportOptions::default())
            .expect("registry auto-detect dotx");
        assert_eq!(auto_tpl.format, FormatId::Dotx);
        assert_eq!(auto_tpl.package.package_kind(), PackageKind::Document);

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let cancel_import = ImportOptions {
            cancel: cancelled.clone(),
            ..ImportOptions::default()
        };
        let cancel_export = ExportOptions {
            cancel: cancelled,
            ..ExportOptions::default()
        };
        assert_eq!(
            DocumentImporter::import(&DocxCodec, &doc_bytes, &cancel_import).unwrap_err(),
            IoError::Cancelled
        );
        assert_eq!(
            DocumentImporter::import(&DotxCodec, &tpl_bytes, &cancel_import).unwrap_err(),
            IoError::Cancelled
        );
        assert_eq!(
            DocumentExporter::export(&DocxCodec, &export_ctx(&doc), &cancel_export).unwrap_err(),
            IoError::Cancelled
        );
        assert_eq!(
            DocumentExporter::export(&DotxCodec, &export_ctx(&tpl), &cancel_export).unwrap_err(),
            IoError::Cancelled
        );

        let tiny_limits = ResourceLimits {
            max_package_bytes: 4,
            ..ResourceLimits::DEFAULT
        };
        assert!(matches!(
            DocumentImporter::import(
                &DocxCodec,
                &doc_bytes,
                &ImportOptions {
                    limits: tiny_limits,
                    ..ImportOptions::default()
                }
            ),
            Err(IoError::LimitExceeded(_))
        ));
        assert!(matches!(
            DocumentImporter::import(
                &DotxCodec,
                &tpl_bytes,
                &ImportOptions {
                    limits: tiny_limits,
                    ..ImportOptions::default()
                }
            ),
            Err(IoError::LimitExceeded(_))
        ));
        assert!(matches!(
            DocumentExporter::export(
                &DocxCodec,
                &export_ctx(&doc),
                &ExportOptions {
                    limits: tiny_limits,
                    ..ExportOptions::default()
                }
            ),
            Err(IoError::LimitExceeded(_))
        ));
        assert!(matches!(
            DocumentExporter::export(
                &DotxCodec,
                &export_ctx(&tpl),
                &ExportOptions {
                    limits: tiny_limits,
                    ..ExportOptions::default()
                }
            ),
            Err(IoError::LimitExceeded(_))
        ));
    }

    fn build_legacy_transitional_fixture() -> Vec<u8> {
        use rocx_store::{
            CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
            CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_OFFICE_DOCUMENT,
            REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
        };

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let trans_root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let trans_doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let trans_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:tbl>
                        <w:tblPr><w:tblLook w:val="04A0"/></w:tblPr>
                        <w:tr><w:tc><w:p>
                            <w:ins w:id="1" w:author="Editor" w:date="2026-06-01 12:30:00">
                                <w:r><w:t>Hello Strict</w:t></w:r>
                            </w:ins>
                        </w:p></w:tc></w:tr>
                    </w:tbl>
                </w:body>
            </w:document>"#
        );
        let trans_styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let trans_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:writeProtection w:edit="readOnly" w:enforcement="1" w:cryptAlgorithmClass="hash" w:hash="abcd=="/></w:settings>"#
        );
        write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), trans_root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                trans_doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), trans_doc.as_bytes()),
            ("word/styles.xml".to_owned(), trans_styles.as_bytes()),
            ("word/settings.xml".to_owned(), trans_settings.as_bytes()),
        ])
        .unwrap()
    }

    #[test]
    fn strict_ooxml_export_preserve_upgrade_and_downgrade_roundtrip() {
        use rocx_store::{OoxmlConformance, WML_NS, read_zip_bounded};

        let trans_zip = build_legacy_transitional_fixture();
        let imported_trans =
            DocumentImporter::import(&DocxCodec, &trans_zip, &ImportOptions::default())
                .expect("import transitional");
        assert_eq!(
            imported_trans.package.conformance(),
            OoxmlConformance::Transitional
        );

        // 1. Default (`Preserve`) keeps Transitional package Transitional with zero warnings.
        let preserved_trans = DocumentExporter::export(
            &DocxCodec,
            &export_ctx(&imported_trans.package),
            &ExportOptions::default(),
        )
        .expect("preserve transitional");
        assert!(preserved_trans.warnings.is_empty());
        assert!(preserved_trans.diagnostics.is_empty());
        let preserved_zip =
            read_zip_bounded(&preserved_trans.bytes, &ResourceLimits::DEFAULT).unwrap();
        let preserved_doc =
            std::str::from_utf8(&preserved_zip.get("word/document.xml").unwrap().bytes).unwrap();
        assert!(preserved_doc.contains(WML_NS));
        assert!(!preserved_doc.contains("purl.oclc.org"));

        // 2. Explicit `Strict` export upgrades Transitional -> Strict, normalizes dates, and drops
        //    Transitional legacy attributes with Loss warnings + diagnostics.
        let strict_opts = ExportOptions {
            ooxml_conformance: OoxmlExportConformance::Strict,
            ..ExportOptions::default()
        };
        let exported_strict = DocumentExporter::export(
            &DocxCodec,
            &export_ctx(&imported_trans.package),
            &strict_opts,
        )
        .expect("explicit strict export");
        assert!(
            exported_strict
                .warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("tblLook"))
        );
        assert!(
            exported_strict
                .warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("cryptAlgorithmClass"))
        );
        assert!(!exported_strict.diagnostics.is_empty());

        let strict_zip =
            read_zip_bounded(&exported_strict.bytes, &ResourceLimits::DEFAULT).unwrap();
        let strict_rels =
            std::str::from_utf8(&strict_zip.get("_rels/.rels").unwrap().bytes).unwrap();
        assert!(strict_rels.contains(
            "http://purl.oclc.org/ooxml/officeDocument/relationships/officeDocument"
        ));
        let strict_doc =
            std::str::from_utf8(&strict_zip.get("word/document.xml").unwrap().bytes).unwrap();
        assert!(strict_doc.contains("http://purl.oclc.org/ooxml/wordprocessingml/main"));
        assert!(strict_doc.contains(r#"w:conformance="strict""#));
        assert!(strict_doc.contains(r#"w:date="2026-06-01T12:30:00Z""#));
        assert!(!strict_doc.contains(r#"w:val="04A0""#));
        let strict_settings =
            std::str::from_utf8(&strict_zip.get("word/settings.xml").unwrap().bytes).unwrap();
        assert!(!strict_settings.contains("cryptAlgorithmClass"));
        assert!(!strict_settings.contains("w:hash="));
    }

    #[test]
    fn strict_ooxml_lossless_upgrade_downgrade_and_dotx_preserve() {
        use rocx_store::{OoxmlConformance, read_zip_bounded};

        let clean_pkg = build_multipart_package(PackageKind::Document);
        let strict_opts = ExportOptions {
            ooxml_conformance: OoxmlExportConformance::Strict,
            ..ExportOptions::default()
        };
        let clean_strict =
            DocumentExporter::export(&DocxCodec, &export_ctx(&clean_pkg), &strict_opts)
                .expect("clean strict export");
        assert!(clean_strict.warnings.is_empty());
        assert!(clean_strict.diagnostics.is_empty());

        let imported_strict =
            DocumentImporter::import(&DocxCodec, &clean_strict.bytes, &ImportOptions::default())
                .expect("reimport clean strict");
        assert_eq!(imported_strict.package.conformance(), OoxmlConformance::Strict);
        assert!(
            diff_semantic_digests(
                &semantic_digest(&clean_pkg),
                &semantic_digest(&imported_strict.package)
            )
            .is_empty()
        );

        let preserved_strict = DocumentExporter::export(
            &DocxCodec,
            &export_ctx(&imported_strict.package),
            &ExportOptions::default(),
        )
        .expect("preserve strict");
        assert!(preserved_strict.warnings.is_empty());
        let preserved_zip =
            read_zip_bounded(&preserved_strict.bytes, &ResourceLimits::DEFAULT).unwrap();
        let preserved_doc =
            std::str::from_utf8(&preserved_zip.get("word/document.xml").unwrap().bytes).unwrap();
        assert!(preserved_doc.contains("http://purl.oclc.org/ooxml/wordprocessingml/main"));
        assert!(preserved_doc.contains(r#"w:conformance="strict""#));

        // Explicit `Transitional` downgrade on Strict package produces Transitional output.
        let downgrade_opts = ExportOptions {
            ooxml_conformance: OoxmlExportConformance::Transitional,
            ..ExportOptions::default()
        };
        let downgraded = DocumentExporter::export(
            &DocxCodec,
            &export_ctx(&imported_strict.package),
            &downgrade_opts,
        )
        .expect("downgrade strict to transitional");
        assert!(downgraded.warnings.is_empty());
        let downgraded_reimport =
            DocumentImporter::import(&DocxCodec, &downgraded.bytes, &ImportOptions::default())
                .expect("reimport downgraded");
        assert_eq!(
            downgraded_reimport.package.conformance(),
            OoxmlConformance::Transitional
        );
        assert!(
            diff_semantic_digests(
                &semantic_digest(&imported_strict.package),
                &semantic_digest(&downgraded_reimport.package)
            )
            .is_empty()
        );

        // DotxCodec also respects `Preserve` on Strict packages.
        let dotx_strict = DocumentExporter::export(
            &DotxCodec,
            &export_ctx(&imported_strict.package),
            &ExportOptions::default(),
        )
        .expect("preserve strict dotx");
        let dotx_zip = read_zip_bounded(&dotx_strict.bytes, &ResourceLimits::DEFAULT).unwrap();
        let dotx_doc =
            std::str::from_utf8(&dotx_zip.get("word/document.xml").unwrap().bytes).unwrap();
        assert!(dotx_doc.contains("http://purl.oclc.org/ooxml/wordprocessingml/main"));
        assert!(dotx_doc.contains(r#"w:conformance="strict""#));
    }

    fn sha256_hex(bytes: &[u8]) -> String {
        use std::fmt::Write as _;
        use sha2::{Digest, Sha256};

        let digest = Sha256::digest(bytes);
        let mut out = String::with_capacity(digest.len() * 2);
        for byte in digest {
            let _ = write!(&mut out, "{byte:02x}");
        }
        out
    }

    fn attach_inert_macro_and_activex_parts(pkg: &mut OoxmlPackage) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
        use rocx_store::{
            CONTENT_TYPE_ACTIVEX_BIN, CONTENT_TYPE_ACTIVEX_XML, CONTENT_TYPE_VBA_DATA,
            CONTENT_TYPE_VBA_PROJECT, REL_TYPE_ACTIVEX_CONTROL_BINARY, REL_TYPE_CONTROL,
            REL_TYPE_VBA_DATA, REL_TYPE_VBA_PROJECT, TargetMode, add_relationship, ensure_part,
            read_xml_bounded,
        };

        let vba_bytes = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1INERT_VBA_PROJECT".to_vec();
        let activex_bin = b"\xD0\xCF\x11\xE0INERT_ACTIVEX_BIN".to_vec();
        let vba_data_xml = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><wne:vbaSuppData xmlns:wne="http://schemas.microsoft.com/office/word/2006/wordml"/>"#;
        let activex_xml = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><ax:ocx xmlns:ax="http://schemas.microsoft.com/office/2006/activeX" ax:classid="{8BD21D10-EC42-11CE-9E0D-00AA006002F3}"/>"#;

        let main_id = pkg.main_part_id().clone();
        let vba_id = PartId::new("word/vbaProject.bin").unwrap();
        let vba_data_id = PartId::new("word/vbaData.xml").unwrap();
        let ax_xml_id = PartId::new("word/activeX/activeX1.xml").unwrap();
        let ax_bin_id = PartId::new("word/activeX/activeX1.bin").unwrap();

        ensure_raw_part(pkg, vba_id.clone(), CONTENT_TYPE_VBA_PROJECT, vba_bytes.clone()).unwrap();
        ensure_raw_part(
            pkg,
            ax_bin_id.clone(),
            CONTENT_TYPE_ACTIVEX_BIN,
            activex_bin.clone(),
        )
        .unwrap();

        let mut wc = rocx_store::WarningCollector::new(16);
        let raw_vba_data = read_xml_bounded(vba_data_xml, &ResourceLimits::DEFAULT).unwrap();
        let vba_data_part =
            rocx_store::build_ooxml_part(vba_data_id.clone(), CONTENT_TYPE_VBA_DATA, &raw_vba_data, &mut wc)
                .unwrap();
        ensure_part(pkg, vba_data_part).unwrap();

        let raw_ax = read_xml_bounded(activex_xml, &ResourceLimits::DEFAULT).unwrap();
        let ax_part =
            rocx_store::build_ooxml_part(ax_xml_id.clone(), CONTENT_TYPE_ACTIVEX_XML, &raw_ax, &mut wc)
                .unwrap();
        ensure_part(pkg, ax_part).unwrap();

        let _ = add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_VBA_PROJECT,
            "vbaProject.bin",
            TargetMode::Internal,
        )
        .unwrap();
        let _ = add_relationship(
            pkg,
            Some(&vba_id),
            REL_TYPE_VBA_DATA,
            "vbaData.xml",
            TargetMode::Internal,
        )
        .unwrap();
        let _ = add_relationship(
            pkg,
            Some(&main_id),
            REL_TYPE_CONTROL,
            "activeX/activeX1.xml",
            TargetMode::Internal,
        )
        .unwrap();
        let _ = add_relationship(
            pkg,
            Some(&ax_xml_id),
            REL_TYPE_ACTIVEX_CONTROL_BINARY,
            "activeX1.bin",
            TargetMode::Internal,
        )
        .unwrap();

        let vba_data_serialized = pkg.part(&vba_data_id).unwrap().root.clone();
        let _ = vba_data_serialized;
        (vba_bytes, activex_bin, activex_xml.to_vec())
    }

    #[test]
    fn docm_roundtrip_preserves_vba_sha256_and_activex_and_emits_inactive_warning() {
        use rocx_store::{CONTENT_TYPE_DOCUMENT_MACRO_MAIN, list_activex_parts};

        let mut pkg = build_multipart_package(PackageKind::MacroDocument);
        let (vba_bytes, activex_bin, _) = attach_inert_macro_and_activex_parts(&mut pkg);
        let expected_vba_sha = sha256_hex(&vba_bytes);
        let expected_ax_sha = sha256_hex(&activex_bin);

        let exported =
            DocumentExporter::export(&DocmCodec, &export_ctx(&pkg), &ExportOptions::default())
                .expect("export docm");
        assert_eq!(exported.format, FormatId::Docm);

        let registry = FormatRegistry::with_builtin_codecs();
        assert_eq!(
            registry.detect_format(&exported.bytes, None, None),
            Some(FormatId::Docm)
        );
        assert_eq!(
            registry.detect_format(&exported.bytes, Some("docx"), None),
            Some(FormatId::Docm),
            "macro-enabled content type wins over .docx extension"
        );

        let imported =
            registry
                .import_with_auto_detect(&exported.bytes, Some("docm"), None, &ImportOptions::default())
                .expect("import docm");
        assert_eq!(imported.format, FormatId::Docm);
        assert!(!imported.lossy_source);
        assert_eq!(imported.package.package_kind(), PackageKind::MacroDocument);
        assert_eq!(
            imported
                .package
                .content_types()
                .resolve(imported.package.main_part_id().as_str()),
            Some(CONTENT_TYPE_DOCUMENT_MACRO_MAIN)
        );
        assert!(
            imported
                .warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("inactive")),
            "expected inactive macro warning, got: {:?}",
            imported.warnings
        );

        let vba_id = PartId::new("word/vbaProject.bin").unwrap();
        let vba_data_id = PartId::new("word/vbaData.xml").unwrap();
        let ax_bin_id = PartId::new("word/activeX/activeX1.bin").unwrap();
        let ax_xml_id = PartId::new("word/activeX/activeX1.xml").unwrap();
        assert_eq!(
            sha256_hex(imported.package.raw_part(&vba_id).expect("vbaProject.bin preserved")),
            expected_vba_sha
        );
        assert_eq!(
            sha256_hex(imported.package.raw_part(&ax_bin_id).expect("activeX1.bin preserved")),
            expected_ax_sha
        );
        assert!(imported.package.part(&vba_data_id).is_some());
        assert!(imported.package.part(&ax_xml_id).is_some());
        assert_eq!(list_activex_parts(&imported.package).len(), 2);

        // Dirty edit round-trip preserves vbaProject.bin SHA-256 and MacroDocument content type.
        let mut store = TreePackageStore::new(imported.package);
        let p0 = store.body().index().paragraphs()[0];
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Dirty edit: ".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("dirty edit");
        let dirty_pkg = store.snapshot();
        let dirty_export =
            DocumentExporter::export(&DocmCodec, &export_ctx(&dirty_pkg), &ExportOptions::default())
                .expect("dirty docm export");
        let dirty_reimport =
            DocumentImporter::import(&DocmCodec, &dirty_export.bytes, &ImportOptions::default())
                .expect("dirty docm reimport");
        assert_eq!(dirty_reimport.package.package_kind(), PackageKind::MacroDocument);
        assert_eq!(
            sha256_hex(dirty_reimport.package.raw_part(&vba_id).unwrap()),
            expected_vba_sha
        );
    }

    #[test]
    fn docm_export_as_docx_and_dotx_strips_vba_cleanly() {
        use rocx_store::has_vba_macros;

        let mut pkg = build_multipart_package(PackageKind::MacroDocument);
        let _ = attach_inert_macro_and_activex_parts(&mut pkg);
        let vba_id = PartId::new("word/vbaProject.bin").unwrap();
        let vba_data_id = PartId::new("word/vbaData.xml").unwrap();

        // Saving/exporting .docm as macro-free .docx/.dotx strips VBA cleanly.
        let as_docx =
            DocumentExporter::export(&DocxCodec, &export_ctx(&pkg), &ExportOptions::default())
                .expect("export docm as macro-free docx");
        let docx_reimport =
            DocumentImporter::import(&DocxCodec, &as_docx.bytes, &ImportOptions::default())
                .expect("reimport macro-free docx");
        assert_eq!(docx_reimport.package.package_kind(), PackageKind::Document);
        assert!(!has_vba_macros(&docx_reimport.package));
        assert!(docx_reimport.package.raw_part(&vba_id).is_none());
        assert!(docx_reimport.package.part(&vba_data_id).is_none());
        assert!(docx_reimport.package.content_types().resolve("word/vbaProject.bin").is_none());
        assert!(!docx_reimport.package.content_types().resolved_overrides().contains_key("word/vbadata.xml"));
        assert_ne!(
            docx_reimport.package.content_types().resolve("word/vbaData.xml"),
            Some(rocx_store::CONTENT_TYPE_VBA_DATA)
        );
        assert!(docx_reimport.warnings.is_empty());

        let as_dotx =
            DocumentExporter::export(&DotxCodec, &export_ctx(&pkg), &ExportOptions::default())
                .expect("export docm as macro-free dotx");
        let dotx_reimport = DocumentImporter::import(
            &DotxCodec,
            &as_dotx.bytes,
            &ImportOptions {
                template_open_mode: TemplateOpenMode::EditTemplate,
                ..ImportOptions::default()
            },
        )
        .expect("reimport macro-free dotx");
        assert_eq!(dotx_reimport.package.package_kind(), PackageKind::Template);
        assert!(!has_vba_macros(&dotx_reimport.package));
    }

    #[test]
    fn dotm_codec_supports_edit_and_new_doc_modes_and_macro_stripping() {
        use rocx_store::{CONTENT_TYPE_TEMPLATE_MACRO_MAIN, has_vba_macros};

        let mut pkg = build_multipart_package(PackageKind::MacroTemplate);
        let (vba_bytes, _, _) = attach_inert_macro_and_activex_parts(&mut pkg);
        let expected_vba_sha = sha256_hex(&vba_bytes);

        let exported =
            DocumentExporter::export(&DotmCodec, &export_ctx(&pkg), &ExportOptions::default())
                .expect("export dotm");
        assert_eq!(exported.format, FormatId::Dotm);

        let registry = FormatRegistry::with_builtin_codecs();
        assert_eq!(
            registry.detect_format(&exported.bytes, None, None),
            Some(FormatId::Dotm)
        );
        assert_eq!(
            registry.capabilities(&FormatId::Docm),
            CodecCapabilities {
                can_import: true,
                can_export: true,
                lossy_import: false,
                lossy_export: false,
            }
        );
        assert_eq!(
            registry.capabilities(&FormatId::Dotm),
            CodecCapabilities {
                can_import: true,
                can_export: true,
                lossy_import: false,
                lossy_export: false,
            }
        );

        let edit_dotm = DocumentImporter::import(
            &DotmCodec,
            &exported.bytes,
            &ImportOptions {
                template_open_mode: TemplateOpenMode::EditTemplate,
                ..ImportOptions::default()
            },
        )
        .expect("open dotm for editing");
        assert_eq!(edit_dotm.format, FormatId::Dotm);
        assert_eq!(edit_dotm.package.package_kind(), PackageKind::MacroTemplate);
        assert_eq!(
            edit_dotm
                .package
                .content_types()
                .resolve(edit_dotm.package.main_part_id().as_str()),
            Some(CONTENT_TYPE_TEMPLATE_MACRO_MAIN)
        );
        let vba_id = PartId::new("word/vbaProject.bin").unwrap();
        assert_eq!(
            sha256_hex(edit_dotm.package.raw_part(&vba_id).unwrap()),
            expected_vba_sha
        );
        assert!(
            edit_dotm
                .warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("inactive"))
        );

        let source_path = if cfg!(windows) {
            Path::new(r"C:\Templates\MacroCorp.dotm").to_path_buf()
        } else {
            Path::new("/tmp/Templates/MacroCorp.dotm").to_path_buf()
        };
        let new_doc = DocumentImporter::import(
            &DotmCodec,
            &exported.bytes,
            &ImportOptions {
                template_open_mode: TemplateOpenMode::OpenAsNewDocument,
                source_path: Some(source_path),
                is_global_normal: false,
                ..ImportOptions::default()
            },
        )
        .expect("new doc from dotm");
        assert_eq!(new_doc.package.package_kind(), PackageKind::Document);
        assert!(!has_vba_macros(&new_doc.package));
        assert!(has_attached_template_element(&new_doc.package));
        assert!(
            new_doc
                .warnings
                .iter()
                .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("inactive"))
        );

        // Respects max_warnings = 0.
        let silent = DocumentImporter::import(
            &DotmCodec,
            &exported.bytes,
            &ImportOptions {
                limits: ResourceLimits {
                    max_warnings: 0,
                    ..ResourceLimits::DEFAULT
                },
                template_open_mode: TemplateOpenMode::EditTemplate,
                ..ImportOptions::default()
            },
        )
        .expect("dotm import with max_warnings=0");
        assert!(silent.warnings.is_empty());
    }

    #[test]
    fn mock_pro_crypto_provider_roundtrips_encrypted_ooxml_and_community_fails_closed() {
        use std::sync::Arc;

        use rocx_contracts::{
            OoxmlCryptoProvider, SecretCredential, SecurityProviders,
        };
        use rocx_store::{
            CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN, CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
            REL_TYPE_DIGITAL_SIGNATURE, REL_TYPE_DIGITAL_SIGNATURE_ORIGIN, TargetMode,
            add_relationship, ensure_part,
        };

        struct MockXorOle2Crypto;
        const MOCK_HEADER: &[u8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1, b'M', b'K'];

        impl OoxmlCryptoProvider for MockXorOle2Crypto {
            fn is_encrypted_container(&self, bytes: &[u8]) -> bool {
                bytes.starts_with(MOCK_HEADER)
            }

            fn decrypt_package(
                &self,
                bytes: &[u8],
                credential: &SecretCredential,
                _limits: &ResourceLimits,
            ) -> Result<Vec<u8>, EngineError> {
                let payload = bytes
                    .strip_prefix(MOCK_HEADER)
                    .ok_or(EngineError::EncryptedDocumentUnsupported)?;
                if credential.as_str() != "pro-secret" {
                    return Err(EngineError::SecurityViolation("wrong password".to_owned()));
                }
                Ok(payload.iter().map(|b| b ^ 0x5A).collect())
            }

            fn encrypt_package(
                &self,
                package_bytes: &[u8],
                credential: &SecretCredential,
                _limits: &ResourceLimits,
            ) -> Result<Vec<u8>, EngineError> {
                if credential.is_empty() {
                    return Err(EngineError::SecurityViolation(
                        "password must not be empty".to_owned(),
                    ));
                }
                let mut out = MOCK_HEADER.to_vec();
                out.extend(package_bytes.iter().map(|b| b ^ 0x5A));
                Ok(out)
            }
        }

        let pkg = build_multipart_package(PackageKind::Document);
        let ctx = export_ctx(&pkg);
        let cred = SecretCredential::new("pro-secret");

        // Community registry fails closed on encrypted export.
        let community_registry = FormatRegistry::with_builtin_codecs();
        let community_export_err = community_registry
            .export_bytes(
                &FormatId::Docx,
                &ctx,
                &ExportOptions {
                    password: Some(cred.clone()),
                    ..ExportOptions::default()
                },
            )
            .expect_err("community must reject password-protected export");
        assert!(community_export_err.is_encrypted_document());

        // Pro registry encrypts on export and decrypts on import.
        let pro_registry = FormatRegistry::with_builtin_codecs().with_security_providers(
            SecurityProviders::community().with_crypto(Arc::new(MockXorOle2Crypto)),
        );
        let encrypted = pro_registry
            .export_bytes(
                &FormatId::Docx,
                &ctx,
                &ExportOptions {
                    password: Some(cred.clone()),
                    ..ExportOptions::default()
                },
            )
            .expect("pro encrypted export");
        assert!(encrypted.bytes.starts_with(MOCK_HEADER));

        // Community fails closed on the Pro-encrypted container.
        let community_import_err = community_registry
            .import_with_auto_detect(
                &encrypted.bytes,
                Some("docx"),
                None,
                &ImportOptions {
                    password: Some(cred.clone()),
                    ..ImportOptions::default()
                },
            )
            .expect_err("community must reject encrypted container");
        assert!(community_import_err.is_encrypted_document());

        // Pro without password fails with SecurityViolation; wrong password fails cleanly.
        assert!(matches!(
            pro_registry.import_bytes(&FormatId::Docx, &encrypted.bytes, &ImportOptions::default()),
            Err(IoError::Engine(EngineError::SecurityViolation(_)))
        ));
        assert!(matches!(
            pro_registry.import_bytes(
                &FormatId::Docx,
                &encrypted.bytes,
                &ImportOptions {
                    password: Some(SecretCredential::new("wrong")),
                    ..ImportOptions::default()
                }
            ),
            Err(IoError::Engine(EngineError::SecurityViolation(_)))
        ));

        // Pro with right password round-trips seamlessly.
        let decrypted = pro_registry
            .import_with_auto_detect(
                &encrypted.bytes,
                Some("docx"),
                None,
                &ImportOptions {
                    password: Some(cred),
                    ..ImportOptions::default()
                },
            )
            .expect("pro encrypted import");
        assert!(
            diff_semantic_digests(&semantic_digest(&pkg), &semantic_digest(&decrypted.package))
                .is_empty()
        );

        // Signature stripping option cleans `_xmlsignatures/*` during export.
        let mut signed = OoxmlPackage::new_blank();
        let origin_id = PartId::new("_xmlsignatures/origin.sigs").unwrap();
        let sig_id = PartId::new("_xmlsignatures/sig1.xml").unwrap();
        ensure_raw_part(
            &mut signed,
            origin_id.clone(),
            CONTENT_TYPE_DIGITAL_SIGNATURE_ORIGIN,
            Vec::new(),
        )
        .unwrap();
        let raw_xml = rocx_store::read_xml_bounded(
            br#"<?xml version="1.0" encoding="UTF-8"?><Signature xmlns="http://www.w3.org/2000/09/xmldsig#"/>"#,
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
        let mut wc = rocx_store::WarningCollector::new(8);
        let sig_part = rocx_store::build_ooxml_part(
            sig_id,
            CONTENT_TYPE_DIGITAL_SIGNATURE_XML,
            &raw_xml,
            &mut wc,
        )
        .unwrap();
        ensure_part(&mut signed, sig_part).unwrap();
        let _ = add_relationship(
            &mut signed,
            None,
            REL_TYPE_DIGITAL_SIGNATURE_ORIGIN,
            "_xmlsignatures/origin.sigs",
            TargetMode::Internal,
        )
        .unwrap();
        let _ = add_relationship(
            &mut signed,
            Some(&origin_id),
            REL_TYPE_DIGITAL_SIGNATURE,
            "sig1.xml",
            TargetMode::Internal,
        )
        .unwrap();
        assert!(signed.has_digital_signatures());

        let stripped_export = community_registry
            .export_bytes(
                &FormatId::Docx,
                &export_ctx(&signed),
                &ExportOptions {
                    strip_digital_signatures: true,
                    ..ExportOptions::default()
                },
            )
            .expect("export stripping digital signatures");
        let reopened = community_registry
            .import_bytes(
                &FormatId::Docx,
                &stripped_export.bytes,
                &ImportOptions::default(),
            )
            .expect("reimport stripped package");
        assert!(!reopened.package.has_digital_signatures());
        assert!(signed.has_digital_signatures());
    }

    #[test]
    fn export_with_embed_fonts_and_recompute_app_props_round_trips_and_defaults_keep_off() {
        let mut pkg = OoxmlPackage::new_blank();
        let doc_part = pkg.main_part_id().clone();
        let para_id = pkg
            .main_part()
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("body"))
            .unwrap()
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("p"))
            .unwrap()
            .id;
        let mut store = rocx_store::TreeDocumentStore::new(pkg);
        store
            .transact([TreeDocOp::InsertText {
                paragraph_id: para_id,
                offset: 0,
                text: "Subsetted Calibri text 123".to_owned(),
            }])
            .expect("insert text");
        pkg = store.snapshot();

        let font_table_id = PartId::new("word/fontTable.xml").unwrap();
        let app_props_id = PartId::new("docProps/app.xml").unwrap();

        // Default export must not embed fonts or fabricate app.xml when disabled.
        let default_art = DocxCodec
            .export(&export_ctx(&pkg), &ExportOptions::default())
            .expect("default export");
        let default_reopened = DocxCodec
            .import(&default_art.bytes, &ImportOptions::default())
            .expect("default import");
        assert!(default_reopened.package.part(&font_table_id).is_none());
        assert!(default_reopened.package.part(&app_props_id).is_none());

        // Export with embed_fonts + recompute_app_properties enabled.
        let art = DocxCodec
            .export(
                &export_ctx(&pkg),
                &ExportOptions {
                    embed_fonts: true,
                    recompute_app_properties: true,
                    ..ExportOptions::default()
                },
            )
            .expect("export with embed_fonts + recompute_app_properties");
        let reopened = DocxCodec
            .import(&art.bytes, &ImportOptions::default())
            .expect("reimport embedded package");

        let app_part = reopened
            .package
            .part(&app_props_id)
            .expect("app.xml created");
        let app_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(app_part).expect("serialize app"),
        )
        .unwrap();
        assert!(app_xml.contains("<Application>Rocx</Application>"));
        assert!(!app_xml.contains("MIT"));

        let font_table = reopened
            .package
            .part(&font_table_id)
            .expect("fontTable.xml written");
        let ft_xml = String::from_utf8(
            rocx_store::serialize_ooxml_part(font_table).expect("serialize fontTable"),
        )
        .unwrap();
        assert!(ft_xml.contains("embedRegular"));
        assert!(ft_xml.contains("fontKey="));

        // Extract fontKey from <w:embedRegular w:fontKey="{...}"/> and verify ODTTF deobfuscation.
        let embed_el = font_table
            .root
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.is_wml("font"))
            .flat_map(|f| f.children.iter().filter_map(OoxmlNode::as_element))
            .find(|e| e.is_wml("embedRegular"))
            .expect("embedRegular element");
        let font_key = embed_el
            .attr(&rocx_store::XmlNamespace::Wml, "fontKey")
            .expect("fontKey attr");
        let rel_id = embed_el
            .attr(&rocx_store::XmlNamespace::Rels, "id")
            .expect("r:id attr");
        let font_rel = reopened
            .package
            .relationships()
            .for_owner(Some(&font_table_id))
            .iter()
            .find(|r| r.id == rel_id)
            .expect("font relationship");
        let font_part_id = font_rel
            .resolved_target
            .clone()
            .unwrap_or_else(|| PartId::new(format!("word/{}", font_rel.raw_target)).unwrap());
        let raw_odttf = reopened
            .package
            .raw_part(&font_part_id)
            .expect("odttf raw part present");
        let restored = rocx_fonts::deobfuscate_odttf(font_key, raw_odttf)
            .expect("embedded odttf deobfuscates to valid SFNT");
        assert!(reopened.package.part(&doc_part).is_some());
        assert!(restored.len() > 100);

        // Exceeding max_package_bytes during font embedding must reject cleanly upfront.
        let mut tight_limits = ResourceLimits::DEFAULT;
        tight_limits.max_package_bytes = 512;
        let err = DocxCodec
            .export(
                &export_ctx(&pkg),
                &ExportOptions {
                    limits: tight_limits,
                    embed_fonts: true,
                    ..ExportOptions::default()
                },
            )
            .expect_err("tiny max_package_bytes rejects embedded font");
        assert!(matches!(err, IoError::LimitExceeded(_)));
    }
}
