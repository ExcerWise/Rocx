use super::*;

pub(super) fn non_empty_env_path<F>(read_env: &mut F, key: &str) -> Option<PathBuf>
where
    F: FnMut(&str) -> Option<std::ffi::OsString>,
{
    read_env(key)
        .filter(|val| !val.is_empty())
        .map(PathBuf::from)
}

/// Returns the platform-standard per-user templates directory (`Rocx/Templates`).
#[must_use]
pub fn default_templates_dir() -> Option<PathBuf> {
    default_templates_dir_with_env(|key| std::env::var_os(key))
}

pub(super) fn default_templates_dir_with_env<F>(mut read_env: F) -> Option<PathBuf>
where
    F: FnMut(&str) -> Option<std::ffi::OsString>,
{
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = non_empty_env_path(&mut read_env, "APPDATA") {
            return Some(appdata.join("Rocx").join("Templates"));
        }
        non_empty_env_path(&mut read_env, "USERPROFILE").map(|home| {
            home.join("AppData")
                .join("Roaming")
                .join("Rocx")
                .join("Templates")
        })
    }
    #[cfg(target_os = "macos")]
    {
        non_empty_env_path(&mut read_env, "HOME").map(|home| {
            home.join("Library")
                .join("Application Support")
                .join("Rocx")
                .join("Templates")
        })
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = non_empty_env_path(&mut read_env, "XDG_DATA_HOME") {
            return Some(xdg.join("Rocx").join("Templates"));
        }
        non_empty_env_path(&mut read_env, "HOME").map(|home| {
            home.join(".local")
                .join("share")
                .join("Rocx")
                .join("Templates")
        })
    }
    #[cfg(not(any(target_os = "windows", unix)))]
    {
        let _ = &mut read_env;
        None
    }
}

pub(super) fn read_template_file_bounded(
    path: &Path,
    limits: &ResourceLimits,
) -> Result<Vec<u8>, StoreError> {
    let file = std::fs::File::open(path)?;
    let meta = file.metadata()?;
    if meta.len() > limits.max_package_bytes as u64 {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!(
                "template file size {} exceeds max_package_bytes {}",
                meta.len(),
                limits.max_package_bytes
            ),
        )));
    }
    let cap = limits.max_package_bytes.saturating_add(1);
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(64 * 1024));
    file.take(cap as u64).read_to_end(&mut bytes)?;
    if bytes.len() > limits.max_package_bytes {
        return Err(StoreError::Contract(EngineError::ResourceLimitExceeded(
            format!(
                "template file size exceeds max_package_bytes {}",
                limits.max_package_bytes
            ),
        )));
    }
    Ok(bytes)
}

pub(super) fn has_dotx_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dotx"))
}

pub(super) fn canonicalize_inside_trusted_dir(
    trusted_dir: &Path,
    candidate: &Path,
) -> Option<PathBuf> {
    let canonical_trusted = std::fs::canonicalize(trusted_dir).ok()?;
    let canonical_target = std::fs::canonicalize(candidate).ok()?;
    if !canonical_target.starts_with(&canonical_trusted)
        || canonical_target == canonical_trusted
        || !has_dotx_extension(&canonical_target)
    {
        return None;
    }
    Some(canonical_target)
}

/// Loads `Normal.dotx` from `config` when present, or returns [`embedded_default_normal_dotx`].
pub fn load_or_default_normal_template(
    config: &TemplatesConfig,
    limits: &ResourceLimits,
) -> Result<(OoxmlPackage, Vec<ImportWarning>), StoreError> {
    load_or_default_normal_template_for_lang(config, "en-US", limits)
}

/// Loads `Normal.dotx` from `config` when present, or returns [`embedded_default_normal_dotx_for_lang`].
pub fn load_or_default_normal_template_for_lang(
    config: &TemplatesConfig,
    lang_tag: &str,
    limits: &ResourceLimits,
) -> Result<(OoxmlPackage, Vec<ImportWarning>), StoreError> {
    let Some(dir) = &config.templates_dir else {
        return Ok((embedded_default_normal_dotx_for_lang(lang_tag), Vec::new()));
    };
    let candidate = dir.join(&config.normal_template_filename);
    match std::fs::symlink_metadata(&candidate) {
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Ok((embedded_default_normal_dotx_for_lang(lang_tag), Vec::new()));
        }
        Err(err) => return Err(StoreError::Io(err.to_string())),
        Ok(_) => {}
    }

    let Some(canonical_target) = canonicalize_inside_trusted_dir(dir, &candidate) else {
        return Err(StoreError::Contract(EngineError::SecurityViolation(
            "Normal.dotx resolves outside the configured templates directory".to_owned(),
        )));
    };
    let bytes = read_template_file_bounded(&canonical_target, limits)?;
    open_template_for_editing(&bytes, limits)
}

pub(super) fn collect_rels_ids_in_element(elem: &OoxmlElement, out: &mut HashSet<String>) {
    for attr in &elem.attributes {
        if attr.namespace == XmlNamespace::Rels && attr.local_name.as_ref() == "id" {
            out.insert(attr.value.as_ref().to_owned());
        }
    }
    for child in &elem.children {
        if let Some(child_elem) = child.as_element() {
            collect_rels_ids_in_element(child_elem, out);
        }
    }
}

pub(crate) fn strip_attached_template(pkg: &mut OoxmlPackage) -> Result<(), StoreError> {
    let Some(settings_id) = settings_part_id(pkg) else {
        return Ok(());
    };
    upsert_settings_element(pkg, "attachedTemplate", None)?;

    let mut still_referenced = HashSet::new();
    if let Some(settings_part) = pkg.part(&settings_id) {
        collect_rels_ids_in_element(&settings_part.root, &mut still_referenced);
    }

    let doomed_rel_ids: Vec<String> = pkg
        .relationships()
        .for_owner(Some(&settings_id))
        .iter()
        .filter(|rel| {
            rel.rel_type == REL_TYPE_ATTACHED_TEMPLATE && !still_referenced.contains(&rel.id)
        })
        .map(|rel| rel.id.clone())
        .collect();

    for rel_id in doomed_rel_ids {
        remove_relationship(pkg, Some(&settings_id), &rel_id)?;
    }
    Ok(())
}

pub(super) fn is_unreserved_uri_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')
}

pub(super) fn push_percent_encoded_segment(out: &mut String, segment: &str) {
    for &b in segment.as_bytes() {
        if is_unreserved_uri_byte(b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
}

pub(super) fn is_windows_drive_str(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

pub(super) fn path_to_file_uri(path: &Path) -> Result<String, StoreError> {
    let abs = if path.is_relative() {
        std::env::current_dir()?.join(path)
    } else {
        path.to_path_buf()
    };
    let raw = abs
        .to_str()
        .ok_or_else(|| StoreError::InvalidArgs("template path is not valid UTF-8".to_owned()))?;

    let stripped = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    if stripped.starts_with(r"\\")
        || stripped.starts_with("//")
        || stripped.starts_with(r"UNC\")
        || stripped.starts_with("UNC/")
    {
        return Err(StoreError::InvalidArgs(
            "UNC template paths are forbidden for <w:attachedTemplate>".to_owned(),
        ));
    }

    let slash_path = stripped.replace('\\', "/");
    let mut uri = String::from("file:///");
    let rest = if is_windows_drive_str(&slash_path) {
        uri.push_str(&slash_path[..2]);
        let after_drive = &slash_path[2..];
        after_drive.strip_prefix('/').unwrap_or(after_drive)
    } else if let Some(after_root) = slash_path.strip_prefix('/') {
        after_root
    } else {
        return Err(StoreError::InvalidArgs(format!(
            "template path `{raw}` is not an absolute local path"
        )));
    };

    if !rest.is_empty() {
        if is_windows_drive_str(&slash_path) {
            uri.push('/');
        }
        for (idx, seg) in rest.split('/').enumerate() {
            if idx > 0 {
                uri.push('/');
            }
            push_percent_encoded_segment(&mut uri, seg);
        }
    }
    Ok(uri)
}

pub(super) fn attach_template_relationship(
    pkg: &mut OoxmlPackage,
    path: &Path,
) -> Result<PartId, StoreError> {
    let target_uri = path_to_file_uri(path)?;
    let settings_id = ensure_settings_part(pkg)?;
    let rel_id = add_relationship(
        pkg,
        Some(&settings_id),
        REL_TYPE_ATTACHED_TEMPLATE,
        &target_uri,
        TargetMode::External,
    )?;
    let mut alloc = NodeIdAllocator::new();
    let attached_elem = OoxmlElement {
        id: alloc.alloc(),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("attachedTemplate"),
        meta: None,
        attributes: Box::new([OoxmlAttribute::new(
            XmlNamespace::Rels,
            "id",
            Some(Arc::from("r")),
            rel_id,
        )]),
        children: Box::new([]),
    };
    upsert_settings_element(pkg, "attachedTemplate", Some(attached_elem))?;
    Ok(settings_id)
}

pub(super) fn push_unique_part(parts: &mut Vec<PartId>, part_id: PartId) {
    if !parts.contains(&part_id) {
        parts.push(part_id);
    }
}

pub(super) fn part_exists_in_package(pkg: &OoxmlPackage, part_id: &PartId) -> bool {
    pkg.part(part_id).is_some() || pkg.raw_part(part_id).is_some()
}

pub(super) fn is_part_targeted(pkg: &OoxmlPackage, part_id: &PartId) -> bool {
    let target_key = part_name_key(part_id.as_str());
    pkg.relationships().all().any(|rel| {
        rel.target_mode == TargetMode::Internal
            && rel
                .resolved_target
                .as_ref()
                .is_some_and(|t| part_name_key(t.as_str()) == target_key)
    })
}

pub(super) fn relative_rel_target(owner: &PartId, target: &PartId) -> String {
    let owner_dirs: Vec<&str> = owner
        .as_str()
        .rsplit_once('/')
        .map_or(Vec::new(), |(dir, _)| dir.split('/').collect());
    let target_segs: Vec<&str> = target.as_str().split('/').collect();
    let max_common = owner_dirs.len().min(target_segs.len().saturating_sub(1));
    let common = owner_dirs[..max_common]
        .iter()
        .zip(&target_segs[..max_common])
        .take_while(|(a, b)| a.eq_ignore_ascii_case(b))
        .count();

    let mut out = Vec::with_capacity((owner_dirs.len() - common) + (target_segs.len() - common));
    out.extend(std::iter::repeat_n("..", owner_dirs.len() - common));
    out.extend_from_slice(&target_segs[common..]);
    out.join("/")
}

pub(super) fn allocate_unique_theme_part_id(pkg: &OoxmlPackage) -> Result<PartId, StoreError> {
    let default_id =
        PartId::new("word/theme/theme1.xml").map_err(|e| StoreError::BadPartName(e.to_string()))?;
    if !part_exists_in_package(pkg, &default_id) || !is_part_targeted(pkg, &default_id) {
        return Ok(default_id);
    }
    let mut seq = 2usize;
    loop {
        let cand = PartId::new(format!("word/theme/theme{seq}.xml"))
            .map_err(|e| StoreError::BadPartName(e.to_string()))?;
        if !part_exists_in_package(pkg, &cand) {
            return Ok(cand);
        }
        seq = seq.saturating_add(1);
    }
}

pub(super) fn allocate_unique_child_part_id(
    pkg: &OoxmlPackage,
    preferred: &PartId,
) -> Result<PartId, StoreError> {
    if !part_exists_in_package(pkg, preferred) {
        return Ok(preferred.clone());
    }
    let raw = preferred.as_str();
    let (dir, file) = match raw.rsplit_once('/') {
        Some((d, f)) => (Some(d), f),
        None => (None, raw),
    };
    let (stem, ext) = match file.rsplit_once('.') {
        Some((s, e)) => (s, Some(e)),
        None => (file, None),
    };
    let mut seq = 1usize;
    loop {
        let filename = match ext {
            Some(e) => format!("{stem}_{seq}.{e}"),
            None => format!("{stem}_{seq}"),
        };
        let path = match dir {
            Some(d) => format!("{d}/{filename}"),
            None => filename,
        };
        let cand = PartId::new(path).map_err(|e| StoreError::BadPartName(e.to_string()))?;
        if !part_exists_in_package(pkg, &cand) {
            return Ok(cand);
        }
        seq = seq.saturating_add(1);
    }
}

pub(super) fn clear_owned_relationships_and_unreferenced_targets(
    pkg: &mut OoxmlPackage,
    owner: &PartId,
    visited: &mut HashSet<String>,
    depth: usize,
) -> Result<(), StoreError> {
    if depth > MAX_THEME_COPY_DEPTH || !visited.insert(part_name_key(owner.as_str())) {
        return Ok(());
    }
    let owned: Vec<(String, Option<PartId>)> = pkg
        .relationships()
        .for_owner(Some(owner))
        .iter()
        .map(|rel| {
            let resolved = (rel.target_mode == TargetMode::Internal)
                .then(|| rel.resolved_target.clone())
                .flatten();
            (rel.id.clone(), resolved)
        })
        .collect();
    if owned.is_empty() {
        return Ok(());
    }

    for (rel_id, _) in &owned {
        remove_relationship(pkg, Some(owner), rel_id)?;
    }

    for (_, maybe_target) in owned {
        if let Some(target_id) = maybe_target
            && !is_part_targeted(pkg, &target_id)
        {
            clear_owned_relationships_and_unreferenced_targets(
                pkg,
                &target_id,
                visited,
                depth + 1,
            )?;
            let _ = remove_part(pkg, &target_id)?;
        }
    }
    Ok(())
}

pub(super) fn copy_part_payload(
    source: &OoxmlPackage,
    target: &mut OoxmlPackage,
    src_id: &PartId,
    dest_id: &PartId,
) -> Result<(), StoreError> {
    if let Some(src_part) = source.part(src_id) {
        if target.raw_part(dest_id).is_some() {
            let _ = remove_part(target, dest_id)?;
        }
        ensure_part(
            target,
            OoxmlPart {
                part_id: dest_id.clone(),
                content_type: src_part.content_type.clone(),
                root: Arc::clone(&src_part.root),
            },
        )
    } else if let Some(bytes) = source.raw_part(src_id) {
        if target.part(dest_id).is_some() {
            let _ = remove_part(target, dest_id)?;
        }
        let ct = source
            .content_types()
            .resolve(src_id.as_str())
            .unwrap_or("application/octet-stream");
        ensure_raw_part(target, dest_id.clone(), ct, bytes.to_vec())
    } else {
        Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::DanglingRelationshipTarget,
            message: format!("source part `{}` is missing", src_id.as_str()),
        })
    }
}

pub(super) fn copy_child_relationships(
    source: &OoxmlPackage,
    target: &mut OoxmlPackage,
    src_owner: &PartId,
    dest_owner: &PartId,
    copied_parts: &mut BTreeMap<String, PartId>,
    touched: &mut Vec<PartId>,
    depth: usize,
) -> Result<(), StoreError> {
    if depth > MAX_THEME_COPY_DEPTH {
        return Ok(());
    }
    let child_rels = source.relationships().for_owner(Some(src_owner)).to_vec();
    if child_rels.is_empty() {
        return Ok(());
    }

    for child_rel in child_rels {
        if child_rel.target_mode == TargetMode::External {
            add_relationship_preserving_id(
                target,
                Some(dest_owner),
                &child_rel.id,
                &child_rel.rel_type,
                &child_rel.raw_target,
                TargetMode::External,
            )?;
            continue;
        }
        let Some(src_child_id) = child_rel.resolved_target.as_ref() else {
            return Err(StoreError::PackageInvariant {
                code: PackageInvariantCode::DanglingRelationshipTarget,
                message: format!(
                    "relationship `{}` on `{}` has no resolved internal target",
                    child_rel.id,
                    src_owner.as_str()
                ),
            });
        };
        let key = part_name_key(src_child_id.as_str());
        let dest_child_id = if let Some(existing) = copied_parts.get(&key) {
            existing.clone()
        } else {
            let allocated = allocate_unique_child_part_id(target, src_child_id)?;
            copied_parts.insert(key, allocated.clone());
            copy_part_payload(source, target, src_child_id, &allocated)?;
            push_unique_part(touched, allocated.clone());
            copy_child_relationships(
                source,
                target,
                src_child_id,
                &allocated,
                copied_parts,
                touched,
                depth + 1,
            )?;
            allocated
        };

        let rel_target = relative_rel_target(dest_owner, &dest_child_id);
        add_relationship_preserving_id(
            target,
            Some(dest_owner),
            &child_rel.id,
            &child_rel.rel_type,
            &rel_target,
            TargetMode::Internal,
        )?;
    }

    if let Ok(rels_id) = rels_part_for(Some(dest_owner))
        && target.part(&rels_id).is_some()
    {
        push_unique_part(touched, rels_id);
    }
    Ok(())
}

pub(super) fn cleanup_orphaned_theme_parts(pkg: &mut OoxmlPackage) -> Result<(), StoreError> {
    let orphaned_theme_ids: Vec<PartId> = pkg
        .parts()
        .iter()
        .filter(|(id, part)| {
            part.content_type.eq_ignore_ascii_case(CONTENT_TYPE_THEME) && !is_part_targeted(pkg, id)
        })
        .map(|(id, _)| id.clone())
        .chain(
            pkg.raw_parts()
                .keys()
                .filter(|id| {
                    pkg.content_types()
                        .resolve(id.as_str())
                        .is_some_and(|ct| ct.eq_ignore_ascii_case(CONTENT_TYPE_THEME))
                        && !is_part_targeted(pkg, id)
                })
                .cloned(),
        )
        .collect();

    let mut visited = HashSet::new();
    for orphan_id in orphaned_theme_ids {
        clear_owned_relationships_and_unreferenced_targets(pkg, &orphan_id, &mut visited, 0)?;
        let _ = remove_part(pkg, &orphan_id)?;
    }
    Ok(())
}

/// Copies the theme part (`REL_TYPE_THEME`) and its nested theme relationships from `source`
/// into `target`, updating any existing target theme part cleanly without leaving orphans.
pub fn copy_theme_part(
    source: &OoxmlPackage,
    target: &mut OoxmlPackage,
) -> Result<Vec<PartId>, StoreError> {
    let source_main = source.main_part_id();
    let Some(source_theme_rel) = source
        .relationships()
        .for_owner(Some(source_main))
        .iter()
        .find(|rel| rel.rel_type == REL_TYPE_THEME && rel.target_mode == TargetMode::Internal)
    else {
        return Ok(Vec::new());
    };

    let Some(src_theme_id) = source_theme_rel.resolved_target.as_ref() else {
        return Err(StoreError::PackageInvariant {
            code: PackageInvariantCode::DanglingRelationshipTarget,
            message: "source REL_TYPE_THEME relationship has no resolved target".to_owned(),
        });
    };

    let target_main = target.main_part_id().clone();
    let existing_theme_rels: Vec<(String, Option<PartId>)> = target
        .relationships()
        .for_owner(Some(&target_main))
        .iter()
        .filter(|rel| rel.rel_type == REL_TYPE_THEME)
        .map(|rel| {
            let resolved = (rel.target_mode == TargetMode::Internal)
                .then(|| rel.resolved_target.clone())
                .flatten();
            (rel.id.clone(), resolved)
        })
        .collect();

    let mut touched = Vec::new();
    let mut main_rels_changed = false;
    let mut cleanup_visited = HashSet::new();

    for (extra_rel_id, extra_target) in existing_theme_rels.iter().skip(1) {
        remove_relationship(target, Some(&target_main), extra_rel_id)?;
        main_rels_changed = true;
        if let Some(old_id) = extra_target
            && !is_part_targeted(target, old_id)
        {
            clear_owned_relationships_and_unreferenced_targets(
                target,
                old_id,
                &mut cleanup_visited,
                0,
            )?;
            let _ = remove_part(target, old_id)?;
        }
    }

    let (dest_theme_id, needs_main_rel) = match existing_theme_rels.first() {
        Some((_, Some(existing_id))) => {
            clear_owned_relationships_and_unreferenced_targets(
                target,
                existing_id,
                &mut cleanup_visited,
                0,
            )?;
            let src_is_modeled = source.part(src_theme_id).is_some();
            let dst_is_raw = target.raw_part(existing_id).is_some();
            let dst_is_modeled = target.part(existing_id).is_some();
            if (src_is_modeled && dst_is_raw) || (!src_is_modeled && dst_is_modeled) {
                let _ = remove_part(target, existing_id)?;
                main_rels_changed = true;
                (existing_id.clone(), true)
            } else {
                (existing_id.clone(), false)
            }
        }
        Some((bad_rel_id, None)) => {
            remove_relationship(target, Some(&target_main), bad_rel_id)?;
            main_rels_changed = true;
            (allocate_unique_theme_part_id(target)?, true)
        }
        None => (allocate_unique_theme_part_id(target)?, true),
    };

    if needs_main_rel
        && part_exists_in_package(target, &dest_theme_id)
        && !is_part_targeted(target, &dest_theme_id)
    {
        clear_owned_relationships_and_unreferenced_targets(
            target,
            &dest_theme_id,
            &mut cleanup_visited,
            0,
        )?;
        let _ = remove_part(target, &dest_theme_id)?;
    }

    copy_part_payload(source, target, src_theme_id, &dest_theme_id)?;
    push_unique_part(&mut touched, dest_theme_id.clone());

    let mut copied_parts = BTreeMap::new();
    copied_parts.insert(part_name_key(src_theme_id.as_str()), dest_theme_id.clone());
    copy_child_relationships(
        source,
        target,
        src_theme_id,
        &dest_theme_id,
        &mut copied_parts,
        &mut touched,
        0,
    )?;

    if needs_main_rel {
        let rel_target = relative_rel_target(&target_main, &dest_theme_id);
        add_relationship(
            target,
            Some(&target_main),
            REL_TYPE_THEME,
            &rel_target,
            TargetMode::Internal,
        )?;
        main_rels_changed = true;
    }

    cleanup_orphaned_theme_parts(target)?;

    if main_rels_changed && let Ok(main_rels_id) = rels_part_for(Some(&target_main)) {
        push_unique_part(&mut touched, main_rels_id);
    }

    Ok(touched)
}

/// Enables or removes `<w:updateStylesOnOpen/>` in `word/settings.xml`, preserving all other
/// settings elements such as `<w:trackRevisions/>`, `<w:documentProtection/>`, and `<w:attachedTemplate/>`.
pub fn set_update_styles_on_open(
    pkg: &mut OoxmlPackage,
    enabled: bool,
) -> Result<PartId, StoreError> {
    if enabled {
        let settings_id = ensure_settings_part(pkg)?;
        let mut alloc = NodeIdAllocator::new();
        let elem = OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("updateStylesOnOpen"),
            meta: None,
            attributes: Box::new([]),
            children: Box::new([]),
        };
        upsert_settings_element(pkg, "updateStylesOnOpen", Some(elem))?;
        Ok(settings_id)
    } else {
        let existing_id = settings_part_id(pkg);
        let outcome = upsert_settings_element(pkg, "updateStylesOnOpen", None)?;
        if let Some(id) = outcome.settings_part_id.or(existing_id) {
            Ok(id)
        } else {
            PartId::new("word/settings.xml").map_err(|e| StoreError::BadPartName(e.to_string()))
        }
    }
}
