use super::{
    Arc, AttachedTemplateStatus, ImportWarning, NodeIdAllocator, OoxmlElement, OoxmlNode,
    OoxmlPackage, PackageInvariantCode, PackageKind, PageOrientation, PartId, PartIndex, Path,
    PathBuf, REL_TYPE_ATTACHED_TEMPLATE, ResourceLimits, StoreError, StoreRejection,
    StyleImportReport, TargetMode, TemplateApplyOptions, TemplateTargetPolicy,
    TemplateUpdateOutcome, TreeDocOp, XmlNamespace, apply_section_op, attach_template_relationship,
    body_sect_pr, canonicalize_inside_trusted_dir, classify_attached_template_target,
    copy_theme_part, find_wml_child, import_styles_from_template, push_unique_part,
    read_template_file_bounded, rels_part_for, set_main_document_content_type,
    set_update_styles_on_open, settings_part_id, strip_attached_template, strip_vba_macros,
};

pub(super) fn apply_page_setup_from_package(
    pkg: &mut OoxmlPackage,
    source: &OoxmlPackage,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreError> {
    if let Some(body) = find_wml_child(&source.main_part().root, "body")
        && let Some(sect) = body_sect_pr(body)
        && let Some(pg_sz) = find_wml_child(sect, "pgSz")
    {
        let width_tw = pg_sz.wml_attr("w").and_then(|s| s.parse::<i32>().ok());
        let height_tw = pg_sz.wml_attr("h").and_then(|s| s.parse::<i32>().ok());
        if width_tw.is_some() || height_tw.is_some() {
            let orient = if pg_sz.wml_attr("orient") == Some("landscape") {
                PageOrientation::Landscape
            } else {
                PageOrientation::Portrait
            };
            let main_id = pkg.main_part_id().clone();
            let mut index = PartIndex::build(pkg.main_part());
            let mut alloc = NodeIdAllocator::from_part(pkg.main_part());
            let summary = apply_section_op(
                pkg,
                &mut index,
                &main_id,
                &TreeDocOp::SetSectionProperties {
                    page_width_twips: width_tw,
                    page_height_twips: height_tw,
                    orientation: Some(orient),
                    margin_top_twips: None,
                    margin_right_twips: None,
                    margin_bottom_twips: None,
                    margin_left_twips: None,
                    anchor_paragraph_id: None,
                },
                &mut alloc,
            )
            .map_err(map_style_rejection)?;
            for part_id in summary.touched_parts {
                push_unique_part(touched_parts, part_id);
            }
        }
    }
    Ok(())
}

impl OoxmlPackage {
    /// Links a document created from a template to its source without reading the file.
    /// A sandbox supervisor can supply the path after validating the imported package.
    pub fn with_template_source(mut self, path: &Path) -> Result<Self, StoreError> {
        sync_attached_template_relationship(&mut self, Some(path), &mut Vec::new())?;
        self.validate_invariants()?;
        Ok(self)
    }
}

pub(super) fn sync_attached_template_relationship(
    pkg: &mut OoxmlPackage,
    template_path: Option<&Path>,
    touched_parts: &mut Vec<PartId>,
) -> Result<(), StoreError> {
    let main_rels_id = rels_part_for(Some(pkg.main_part_id())).ok();
    let prev_main_rels_root = main_rels_id
        .as_ref()
        .and_then(|id| pkg.part(id))
        .map(|p| Arc::clone(&p.root));
    let prev_settings_id = settings_part_id(pkg);
    let prev_settings_root = prev_settings_id
        .as_ref()
        .and_then(|id| pkg.part(id))
        .map(|p| Arc::clone(&p.root));
    let prev_settings_rels_id = prev_settings_id
        .as_ref()
        .and_then(|id| rels_part_for(Some(id)).ok());
    let prev_settings_rels_root = prev_settings_rels_id
        .as_ref()
        .and_then(|id| pkg.part(id))
        .map(|p| Arc::clone(&p.root));

    strip_attached_template(pkg)?;

    if let Some(id) = prev_settings_id
        && pkg.part(&id).is_some_and(|p| {
            prev_settings_root
                .as_ref()
                .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
        })
    {
        push_unique_part(touched_parts, id);
    }
    if let Some(rels_id) = prev_settings_rels_id
        && pkg.part(&rels_id).is_some_and(|p| {
            prev_settings_rels_root
                .as_ref()
                .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
        })
    {
        push_unique_part(touched_parts, rels_id);
    }

    if let Some(path) = template_path {
        let settings_id = attach_template_relationship(pkg, path)?;
        push_unique_part(touched_parts, settings_id.clone());
        if let Ok(rels_id) = rels_part_for(Some(&settings_id)) {
            push_unique_part(touched_parts, rels_id);
        }
        if let Some(rels_id) = main_rels_id
            && pkg.part(&rels_id).is_some_and(|p| {
                prev_main_rels_root
                    .as_ref()
                    .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
            })
        {
            push_unique_part(touched_parts, rels_id);
        }
    }
    Ok(())
}

/// Imports styles/`w:docDefaults` from `template`, applies its section `w:pgSz`, and optionally
/// attaches `template_path` via `<w:attachedTemplate>`.
pub fn apply_template_styles_and_page_setup(
    pkg: &mut OoxmlPackage,
    template: &OoxmlPackage,
    template_path: Option<&Path>,
    attach_rel: bool,
) -> Result<StyleImportReport, StoreError> {
    if !template.package_kind().is_template() {
        return Err(StoreError::InvalidArgs(format!(
            "expected Template (.dotx/.dotm) package, got {:?}",
            template.package_kind()
        )));
    }
    template.validate_invariants()?;

    let mut report = import_styles_from_template(pkg, template, None, true, true)
        .map_err(map_style_rejection)?;

    apply_page_setup_from_package(pkg, template, &mut report.touched_parts)?;

    if attach_rel {
        sync_attached_template_relationship(pkg, template_path, &mut report.touched_parts)?;
    }

    pkg.validate_invariants()?;
    Ok(report)
}

/// Applies styles, `w:docDefaults`, theme, page setup, `<w:attachedTemplate>`, and
/// `<w:updateStylesOnOpen/>` from a `.dotx` template or `.docx` master document according to `opts`.
pub fn apply_template_package_with_options(
    pkg: &mut OoxmlPackage,
    source: &OoxmlPackage,
    template_path: Option<&Path>,
    opts: &TemplateApplyOptions,
) -> Result<StyleImportReport, StoreError> {
    source.validate_invariants()?;

    let mut report = import_styles_from_template(
        pkg,
        source,
        None,
        opts.import_doc_defaults,
        opts.overwrite_existing_styles,
    )
    .map_err(map_style_rejection)?;

    for part_id in crate::customizations::import_style_shortcuts_from_template(
        pkg,
        source,
        opts.overwrite_existing_styles,
    )? {
        push_unique_part(&mut report.touched_parts, part_id);
    }

    if opts.copy_theme {
        let main_rels_id = rels_part_for(Some(pkg.main_part_id())).ok();
        let prev_rels_root = main_rels_id
            .as_ref()
            .and_then(|id| pkg.part(id))
            .map(|p| Arc::clone(&p.root));
        for part_id in copy_theme_part(source, pkg)? {
            push_unique_part(&mut report.touched_parts, part_id);
        }
        if let Some(rels_id) = main_rels_id
            && pkg.part(&rels_id).is_some_and(|p| {
                prev_rels_root
                    .as_ref()
                    .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
            })
        {
            push_unique_part(&mut report.touched_parts, rels_id);
        }
    }

    if opts.apply_page_setup {
        apply_page_setup_from_package(pkg, source, &mut report.touched_parts)?;
    }

    if opts.attach_template_rel && source.package_kind().is_template() {
        sync_attached_template_relationship(pkg, template_path, &mut report.touched_parts)?;
    }

    if let Some(auto_update) = opts.update_styles_on_open {
        let main_rels_id = rels_part_for(Some(pkg.main_part_id())).ok();
        let prev_rels_root = main_rels_id
            .as_ref()
            .and_then(|id| pkg.part(id))
            .map(|p| Arc::clone(&p.root));
        let prev_settings_id = settings_part_id(pkg);
        let prev_settings_root = prev_settings_id
            .as_ref()
            .and_then(|id| pkg.part(id))
            .map(|p| Arc::clone(&p.root));

        let settings_id = set_update_styles_on_open(pkg, auto_update)?;

        if pkg.part(&settings_id).is_some_and(|p| {
            prev_settings_root
                .as_ref()
                .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
        }) {
            push_unique_part(&mut report.touched_parts, settings_id);
        }
        if let Some(rels_id) = main_rels_id
            && pkg.part(&rels_id).is_some_and(|p| {
                prev_rels_root
                    .as_ref()
                    .is_none_or(|pr| !Arc::ptr_eq(pr, &p.root))
            })
        {
            push_unique_part(&mut report.touched_parts, rels_id);
        }
    }

    pkg.validate_invariants()?;
    Ok(report)
}

/// Creates a new macro-free `.docx` document cloned from a `.dotx` or `.dotm` template package.
pub fn new_document_from_template(
    template: &OoxmlPackage,
    source_path: Option<&Path>,
    is_global_normal: bool,
) -> Result<OoxmlPackage, StoreError> {
    if !template.package_kind().is_template() {
        return Err(StoreError::InvalidArgs(format!(
            "expected Template (.dotx/.dotm) package, got {:?}",
            template.package_kind()
        )));
    }
    template.validate_invariants()?;

    let mut doc = template.clone();
    strip_vba_macros(&mut doc)?;
    set_main_document_content_type(&mut doc, PackageKind::Document)?;
    strip_attached_template(&mut doc)?;

    if !is_global_normal && let Some(path) = source_path {
        let _ = attach_template_relationship(&mut doc, path)?;
    }

    doc.validate_invariants()?;
    Ok(doc)
}

/// Opens a `.dotx` or `.dotm` template archive directly for editing, preserving its template
/// [`PackageKind`] (`Template` or `MacroTemplate`).
pub fn open_template_for_editing(
    bytes: &[u8],
    limits: &ResourceLimits,
) -> Result<(OoxmlPackage, Vec<ImportWarning>), StoreError> {
    let (pkg, warnings) = OoxmlPackage::from_bytes(bytes, limits)?;
    if !pkg.package_kind().is_template() {
        return Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::InvalidContentType,
            message: format!(
                "expected Word template (.dotx or .dotm) package, found {:?}",
                pkg.package_kind()
            ),
        });
    }
    Ok((pkg, warnings))
}

/// Converts a document or package into a macro-free `.dotx` template, stripping VBA macros and
/// `<w:attachedTemplate>`.
pub fn convert_to_template(pkg: &OoxmlPackage) -> Result<OoxmlPackage, StoreError> {
    pkg.validate_invariants()?;
    let mut out = pkg.clone();
    strip_vba_macros(&mut out)?;
    set_main_document_content_type(&mut out, PackageKind::Template)?;
    strip_attached_template(&mut out)?;
    out.validate_invariants()?;
    Ok(out)
}

/// Converts a document or package into a macro-enabled `.dotm` template, preserving VBA/ActiveX
/// parts and stripping `<w:attachedTemplate>`.
pub fn convert_to_macro_template(pkg: &OoxmlPackage) -> Result<OoxmlPackage, StoreError> {
    pkg.validate_invariants()?;
    let mut out = pkg.clone();
    set_main_document_content_type(&mut out, PackageKind::MacroTemplate)?;
    strip_attached_template(&mut out)?;
    out.validate_invariants()?;
    Ok(out)
}

pub(super) fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub(super) fn percent_decode_utf8(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = bytes.get(i + 1).copied().and_then(hex_nibble)?;
            let lo = bytes.get(i + 2).copied().and_then(hex_nibble)?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let text = String::from_utf8(out).ok()?;
    if text.chars().any(char::is_control) {
        return None;
    }
    Some(text)
}

pub(super) fn strip_leading_slash_for_windows_drive(path: &str) -> &str {
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && (bytes[0] == b'/' || bytes[0] == b'\\')
        && bytes[1].is_ascii_alphabetic()
        && bytes[2] == b':'
        && (bytes.len() == 3 || bytes[3] == b'/' || bytes[3] == b'\\')
    {
        &path[1..]
    } else {
        path
    }
}

pub(super) fn decode_local_template_path(raw_target: &str) -> Option<PathBuf> {
    let cleaned: String = raw_target
        .chars()
        .filter(|c| !c.is_ascii_control())
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        return None;
    }

    let head = trimmed.get(..5);
    if head.is_some_and(|h| h.eq_ignore_ascii_case("file:")) {
        let after_colon = &trimmed[5..];
        let raw_rest = if let Some(after_slashes) = after_colon.strip_prefix("//") {
            let idx = after_slashes.find(['/', '\\'])?;
            &after_slashes[idx..]
        } else {
            after_colon
        };
        let decoded = percent_decode_utf8(raw_rest)?;
        let local = strip_leading_slash_for_windows_drive(&decoded);
        return Some(PathBuf::from(local));
    }

    Some(PathBuf::from(trimmed))
}

pub(super) fn settings_on_off_enabled(elem: &OoxmlElement) -> bool {
    match elem.wml_attr("val") {
        None => true,
        Some(v) => !matches!(v, "0" | "false" | "off"),
    }
}

/// Inspects `<w:attachedTemplate>` and `<w:updateStylesOnOpen/>` in `pkg`.
#[must_use]
pub fn inspect_attached_template(
    pkg: &OoxmlPackage,
    trusted_dir: &Path,
) -> Option<AttachedTemplateStatus> {
    let settings_id = settings_part_id(pkg)?;
    let settings_part = pkg.part(&settings_id)?;

    let attached_elem = settings_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("attachedTemplate"))?;

    let update_styles_on_open = settings_part
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("updateStylesOnOpen"))
        .is_some_and(|e| settings_on_off_enabled(e));

    let rel_id = attached_elem
        .attr(&XmlNamespace::Rels, "id")
        .map(str::to_owned);

    let (raw_target, policy) = match rel_id
        .as_deref()
        .and_then(|rid| pkg.relationships().find_by_id(Some(&settings_id), rid))
    {
        Some(rel)
            if rel.rel_type == REL_TYPE_ATTACHED_TEMPLATE
                && rel.target_mode == TargetMode::External =>
        {
            let policy = classify_attached_template_target(&rel.raw_target, trusted_dir);
            (rel.raw_target.clone(), policy)
        }
        Some(rel) => (rel.raw_target.clone(), TemplateTargetPolicy::Invalid),
        None => (String::new(), TemplateTargetPolicy::Invalid),
    };

    let local_path = matches!(
        policy,
        TemplateTargetPolicy::AllowAutoUpdate | TemplateTargetPolicy::PromptUserLocal
    )
    .then(|| decode_local_template_path(&raw_target))
    .flatten();

    Some(AttachedTemplateStatus {
        rel_id,
        raw_target,
        policy,
        local_path,
        update_styles_on_open,
    })
}

pub(super) fn map_style_rejection(rejection: StoreRejection) -> StoreError {
    match rejection {
        StoreRejection::PackageInvariant(code) => StoreError::PackageInvariant {
            code,
            message: code.to_string(),
        },
        StoreRejection::TreeInvariant(code) => StoreError::TreeInvariant {
            code,
            message: code.to_string(),
        },
        other => StoreError::InvalidArgs(other.to_string()),
    }
}

pub(super) fn load_and_apply_template(
    pkg: &mut OoxmlPackage,
    template_path: &Path,
    limits: &ResourceLimits,
) -> Result<TemplateUpdateOutcome, StoreError> {
    let bytes = read_template_file_bounded(template_path, limits)?;
    let (template_pkg, warnings) = open_template_for_editing(&bytes, limits)?;
    let report = import_styles_from_template(pkg, &template_pkg, None, true, true)
        .map_err(map_style_rejection)?;
    Ok(TemplateUpdateOutcome::UpdatedFromTemplate {
        target: template_path.to_path_buf(),
        report,
        warnings,
    })
}

/// Enforces `<w:attachedTemplate>` trust policy and imports styles when `<w:updateStylesOnOpen/>` is set.
pub fn apply_attached_template_on_open(
    pkg: &mut OoxmlPackage,
    trusted_dir: &Path,
    limits: &ResourceLimits,
    user_confirmed_local: bool,
) -> Result<TemplateUpdateOutcome, StoreError> {
    let Some(status) = inspect_attached_template(pkg, trusted_dir) else {
        return Ok(TemplateUpdateOutcome::NoAttachedTemplate);
    };
    if !status.update_styles_on_open {
        return Ok(TemplateUpdateOutcome::UpdateDisabled);
    }

    match status.policy {
        TemplateTargetPolicy::BlockUnc
        | TemplateTargetPolicy::BlockRemote
        | TemplateTargetPolicy::Invalid => Ok(TemplateUpdateOutcome::Blocked {
            raw_target: status.raw_target,
            policy: status.policy,
            reason: "attached template target is disallowed by security policy".to_owned(),
        }),
        TemplateTargetPolicy::AllowAutoUpdate => {
            let Some(local_path) = status.local_path else {
                return Ok(TemplateUpdateOutcome::Blocked {
                    raw_target: status.raw_target,
                    policy: status.policy,
                    reason: "unable to resolve local template path".to_owned(),
                });
            };
            let Some(canonical_target) = canonicalize_inside_trusted_dir(trusted_dir, &local_path)
            else {
                return Ok(TemplateUpdateOutcome::Blocked {
                    raw_target: status.raw_target,
                    policy: status.policy,
                    reason: "attached template canonical path escapes trusted templates directory"
                        .to_owned(),
                });
            };
            load_and_apply_template(pkg, &canonical_target, limits)
        }
        TemplateTargetPolicy::PromptUserLocal => {
            let Some(local_path) = status.local_path else {
                return Ok(TemplateUpdateOutcome::Blocked {
                    raw_target: status.raw_target,
                    policy: status.policy,
                    reason: "unable to resolve local template path".to_owned(),
                });
            };
            if !user_confirmed_local {
                return Ok(TemplateUpdateOutcome::RequiresUserConsent {
                    raw_target: status.raw_target,
                    local_path,
                });
            }
            load_and_apply_template(pkg, &local_path, limits)
        }
    }
}
