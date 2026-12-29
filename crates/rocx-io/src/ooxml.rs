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
    if !bytes.starts_with(b"PK\x03\x04") || bytes.len() > ResourceLimits::DEFAULT.max_package_bytes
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
                message:
                    "Macro-enabled package opened with macros inactive; no macro code is executed"
                        .to_owned(),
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
                        message:
                            "normalized main content type to Word macro-enabled document (.docm)"
                                .to_owned(),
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
                        message:
                            "normalized main content type to Word macro-enabled template (.dotm)"
                                .to_owned(),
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
        push_macro_inactive_warnings(
            &template,
            &mut warnings,
            opts.limits.max_warnings,
            opened_as_new,
        );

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
mod tests;
