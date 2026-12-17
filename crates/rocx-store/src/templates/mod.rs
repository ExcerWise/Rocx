//! Microsoft Word `.dotx` template workflow and `<w:attachedTemplate>` trust enforcement.

pub mod default_normal;
pub mod gallery;

use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::io::{ErrorKind, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rocx_contracts::{
    EngineError, ImportWarning, PartId, ResourceLimits, TemplateTargetPolicy,
    classify_attached_template_target,
};

use crate::errors::{PackageInvariantCode, StoreError, StoreRejection};
use crate::namespaces::{PrefixTag, XmlNamespace};
use crate::opc::{
    CONTENT_TYPE_THEME, PackageKind, REL_TYPE_ATTACHED_TEMPLATE, REL_TYPE_THEME, TargetMode,
};
use crate::opc_names::{part_name_key, rels_part_for};
use crate::ops::section::{apply_section_op, body_sect_pr};
use crate::package::OoxmlPackage;
use crate::package_edit::{
    add_relationship, add_relationship_preserving_id, ensure_part, ensure_raw_part,
    ensure_settings_part, remove_part, remove_relationship, set_main_document_content_type,
    settings_part_id, strip_vba_macros, upsert_settings_element,
};
use crate::store::{PageOrientation, TreeDocOp};
use crate::styles::model::find_wml_child;
use crate::styles::{StyleImportReport, import_styles_from_template};
use crate::tree::{
    NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement, OoxmlNode, OoxmlPart, PartIndex,
};

pub use default_normal::{
    PAPER_FORMATS, PaperFormatSpec, default_page_size_twips_for_lang,
    default_paper_format_id_for_lang, detect_paper_format_id, embedded_default_normal_dotx,
    embedded_default_normal_dotx_for_lang, paper_format_by_id,
};
pub use gallery::{
    GALLERY_LANGUAGE_TAGS, GalleryTemplateId, GalleryTemplateSpec, build_gallery_template_dotx,
    build_gallery_template_dotx_bytes, gallery_template_metadata_by_filename,
    gallery_templates_for_lang, normalize_gallery_lang_folder,
};

/// Configuration for resolving `Normal.dotx` and trusted template updates.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplatesConfig {
    /// Application templates directory searched for `Normal.dotx` and trusted `.dotx` files.
    pub templates_dir: Option<PathBuf>,
    /// Global normal template filename inside `templates_dir` (defaults to `"Normal.dotx"`).
    pub normal_template_filename: String,
}

impl Default for TemplatesConfig {
    fn default() -> Self {
        Self {
            templates_dir: default_templates_dir(),
            normal_template_filename: "Normal.dotx".to_owned(),
        }
    }
}

impl TemplatesConfig {
    /// Creates a configuration rooted at `templates_dir` with `"Normal.dotx"`.
    #[must_use]
    pub fn with_dir(templates_dir: impl Into<PathBuf>) -> Self {
        Self {
            templates_dir: Some(templates_dir.into()),
            normal_template_filename: "Normal.dotx".to_owned(),
        }
    }

    /// Returns the candidate path for `Normal.dotx` inside `templates_dir`, if configured.
    #[must_use]
    pub fn normal_template_path(&self) -> Option<PathBuf> {
        self.templates_dir
            .as_ref()
            .map(|dir| dir.join(&self.normal_template_filename))
    }
}

/// Inspected `<w:attachedTemplate>` metadata and trust policy from `word/settings.xml`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedTemplateStatus {
    /// Authored relationship `Id` referenced by `<w:attachedTemplate r:id="..."/>`.
    pub rel_id: Option<String>,
    /// Verbatim target string from `word/_rels/settings.xml.rels`.
    pub raw_target: String,
    /// Trust classification relative to the trusted templates directory.
    pub policy: TemplateTargetPolicy,
    /// Decoded local filesystem path when `policy` permits local resolution.
    pub local_path: Option<PathBuf>,
    /// Whether `<w:updateStylesOnOpen/>` is active in `word/settings.xml`.
    pub update_styles_on_open: bool,
}

/// Result of evaluating `<w:attachedTemplate>` + `<w:updateStylesOnOpen/>` when opening a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplateUpdateOutcome {
    /// Document has no `<w:attachedTemplate>` entry.
    NoAttachedTemplate,
    /// `<w:attachedTemplate>` exists, but `<w:updateStylesOnOpen/>` is absent or disabled.
    UpdateDisabled,
    /// Local `.dotx` outside `trusted_dir` requires explicit user confirmation.
    RequiresUserConsent {
        /// Verbatim authored relationship target.
        raw_target: String,
        /// Decoded local filesystem path awaiting confirmation.
        local_path: PathBuf,
    },
    /// Target was blocked (UNC, remote HTTP/FTP, invalid URI, or symlink/junction escape).
    Blocked {
        /// Verbatim authored relationship target.
        raw_target: String,
        /// Lexical trust policy classification.
        policy: TemplateTargetPolicy,
        /// Human-readable reason the target was blocked.
        reason: String,
    },
    /// Styles were successfully updated from the attached `.dotx` template.
    UpdatedFromTemplate {
        /// Canonical or confirmed local template path that was loaded.
        target: PathBuf,
        /// Summary of imported/overwritten styles and `w:docDefaults`.
        report: StyleImportReport,
        /// Non-fatal import warnings from opening the template archive.
        warnings: Vec<ImportWarning>,
    },
}

fn non_empty_env_path<F>(read_env: &mut F, key: &str) -> Option<PathBuf>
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

fn default_templates_dir_with_env<F>(mut read_env: F) -> Option<PathBuf>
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

fn read_template_file_bounded(path: &Path, limits: &ResourceLimits) -> Result<Vec<u8>, StoreError> {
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

fn has_dotx_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dotx"))
}

fn canonicalize_inside_trusted_dir(trusted_dir: &Path, candidate: &Path) -> Option<PathBuf> {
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

fn collect_rels_ids_in_element(elem: &OoxmlElement, out: &mut HashSet<String>) {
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

fn is_unreserved_uri_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~')
}

fn push_percent_encoded_segment(out: &mut String, segment: &str) {
    for &b in segment.as_bytes() {
        if is_unreserved_uri_byte(b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
}

fn is_windows_drive_str(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn path_to_file_uri(path: &Path) -> Result<String, StoreError> {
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

fn attach_template_relationship(pkg: &mut OoxmlPackage, path: &Path) -> Result<PartId, StoreError> {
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

/// Options controlling how styles, theme, page setup, and template linkage are applied
/// from a `.dotx` template or `.docx` master document onto a target package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateApplyOptions {
    /// Whether imported styles overwrite styles with the same `w:styleId` already in the target.
    pub overwrite_existing_styles: bool,
    /// Whether `w:docDefaults` is imported from the source `word/styles.xml`.
    pub import_doc_defaults: bool,
    /// Whether the source package's theme part (`REL_TYPE_THEME`) is copied into the target.
    pub copy_theme: bool,
    /// Whether section `w:pgSz` from the source body's trailing `w:sectPr` is applied to the target.
    pub apply_page_setup: bool,
    /// Whether `<w:attachedTemplate>` is updated when `source` is a `.dotx` (`PackageKind::Template`).
    pub attach_template_rel: bool,
    /// Optional override for `<w:updateStylesOnOpen/>` in `word/settings.xml` (`Some(true)` enables,
    /// `Some(false)` removes, `None` leaves the existing setting untouched).
    pub update_styles_on_open: Option<bool>,
}

impl Default for TemplateApplyOptions {
    fn default() -> Self {
        Self {
            overwrite_existing_styles: true,
            import_doc_defaults: true,
            copy_theme: true,
            apply_page_setup: false,
            attach_template_rel: true,
            update_styles_on_open: None,
        }
    }
}

const MAX_THEME_COPY_DEPTH: usize = 8;

fn push_unique_part(parts: &mut Vec<PartId>, part_id: PartId) {
    if !parts.contains(&part_id) {
        parts.push(part_id);
    }
}

fn part_exists_in_package(pkg: &OoxmlPackage, part_id: &PartId) -> bool {
    pkg.part(part_id).is_some() || pkg.raw_part(part_id).is_some()
}

fn is_part_targeted(pkg: &OoxmlPackage, part_id: &PartId) -> bool {
    let target_key = part_name_key(part_id.as_str());
    pkg.relationships().all().any(|rel| {
        rel.target_mode == TargetMode::Internal
            && rel
                .resolved_target
                .as_ref()
                .is_some_and(|t| part_name_key(t.as_str()) == target_key)
    })
}

fn relative_rel_target(owner: &PartId, target: &PartId) -> String {
    let owner_dirs: Vec<&str> = owner
        .as_str()
        .rsplit_once('/')
        .map_or(Vec::new(), |(dir, _)| dir.split('/').collect());
    let target_segs: Vec<&str> = target.as_str().split('/').collect();
    let max_common = owner_dirs
        .len()
        .min(target_segs.len().saturating_sub(1));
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

fn allocate_unique_theme_part_id(pkg: &OoxmlPackage) -> Result<PartId, StoreError> {
    let default_id = PartId::new("word/theme/theme1.xml")
        .map_err(|e| StoreError::BadPartName(e.to_string()))?;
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

fn allocate_unique_child_part_id(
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

fn clear_owned_relationships_and_unreferenced_targets(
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

fn copy_part_payload(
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

fn copy_child_relationships(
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

fn cleanup_orphaned_theme_parts(pkg: &mut OoxmlPackage) -> Result<(), StoreError> {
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
pub fn set_update_styles_on_open(pkg: &mut OoxmlPackage, enabled: bool) -> Result<PartId, StoreError> {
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

fn apply_page_setup_from_package(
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

fn sync_attached_template_relationship(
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

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_utf8(input: &str) -> Option<String> {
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

fn strip_leading_slash_for_windows_drive(path: &str) -> &str {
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

fn decode_local_template_path(raw_target: &str) -> Option<PathBuf> {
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

fn settings_on_off_enabled(elem: &OoxmlElement) -> bool {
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

fn map_style_rejection(rejection: StoreRejection) -> StoreError {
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

fn load_and_apply_template(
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

#[cfg(test)]
mod tests;
