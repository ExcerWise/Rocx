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
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_contracts::{EngineError, PartId, ResourceLimits, TemplateTargetPolicy};

    use super::{
        TemplateUpdateOutcome, TemplatesConfig, apply_attached_template_on_open,
        convert_to_macro_template, convert_to_template, default_templates_dir,
        default_templates_dir_with_env, embedded_default_normal_dotx, inspect_attached_template,
        load_or_default_normal_template, new_document_from_template, open_template_for_editing,
    };
    use crate::errors::StoreError;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, PrefixTag, WML_NS, XmlNamespace};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        PackageKind, REL_TYPE_ATTACHED_TEMPLATE, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS,
        REL_TYPE_STYLES, TargetMode, write_zip_deterministic,
    };
    use crate::ops::OoxmlProperty;
    use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
    use crate::package::OoxmlPackage;
    use crate::package_edit::{
        add_relationship, ensure_settings_part, settings_part_id, upsert_settings_element,
    };
    use crate::store::TreePackageStore;
    use crate::styles::{StyleDefinition, StyleKind, StyleOp, StylePatch, get_style};
    use crate::tree::{ElementMeta, NodeIdAllocator, NodeKind, OoxmlAttribute, OoxmlElement};

    static TEMP_COUNTER: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard {
        root: PathBuf,
        junctions_or_symlinks: Vec<PathBuf>,
    }

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "rust_docx_{prefix}_{}_{}",
                std::process::id(),
                seq
            ));
            std::fs::create_dir_all(&root).expect("create temp root");
            Self {
                root,
                junctions_or_symlinks: Vec::new(),
            }
        }

        fn register_link(&mut self, link: PathBuf) {
            self.junctions_or_symlinks.push(link);
        }

        fn path(&self) -> &Path {
            &self.root
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            // Remove directory junctions / symlinks before recursive deletion so external targets are untouched.
            for link in self.junctions_or_symlinks.drain(..).rev() {
                if std::fs::symlink_metadata(&link).is_ok() && std::fs::remove_dir(&link).is_err() {
                    let _ = std::fs::remove_file(&link);
                }
            }
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn assert_d9_roundtrip(pkg: &OoxmlPackage) {
        let bytes = pkg.to_bytes().expect("serialize package");
        let (reopened, warnings) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reopen package");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        for (part_id, part) in pkg.parts() {
            let reopened_part = reopened
                .part(part_id)
                .expect("reopened package missing modeled part");
            assert_eq!(
                canonical_ooxml_fingerprint(part),
                canonical_ooxml_fingerprint(reopened_part),
                "fingerprint mismatch for {}",
                part_id.as_str()
            );
        }
        assert_eq!(
            diff_semantic_digests(&semantic_digest(pkg), &semantic_digest(&reopened)),
            Vec::new()
        );
    }

    fn enable_update_styles_on_open(pkg: &mut OoxmlPackage) {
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
        upsert_settings_element(pkg, "updateStylesOnOpen", Some(elem))
            .expect("set updateStylesOnOpen");
    }

    fn attach_raw_template_target(pkg: &mut OoxmlPackage, raw_target: &str, update_on_open: bool) {
        let settings_id = ensure_settings_part(pkg).expect("ensure settings");
        let rel_id = add_relationship(
            pkg,
            Some(&settings_id),
            REL_TYPE_ATTACHED_TEMPLATE,
            raw_target,
            TargetMode::External,
        )
        .expect("add attachedTemplate rel");
        let mut alloc = NodeIdAllocator::new();
        let elem = OoxmlElement {
            id: alloc.alloc(),
            kind: NodeKind::Generic,
            prefix_tag: PrefixTag::W,
            namespace: XmlNamespace::Wml,
            local_name: Arc::from("attachedTemplate"),
            meta: ElementMeta::from_parts(None, Arc::from([])),
            attributes: Box::new([OoxmlAttribute::new(
                XmlNamespace::Rels,
                "id",
                Some(Arc::from("r")),
                rel_id,
            )]),
            children: Box::new([]),
        };
        upsert_settings_element(pkg, "attachedTemplate", Some(elem))
            .expect("insert attachedTemplate");
        if update_on_open {
            enable_update_styles_on_open(pkg);
        }
    }

    fn build_template_with_style(style_id: &str, color_hex: &str) -> OoxmlPackage {
        let mut store = TreePackageStore::new(embedded_default_normal_dotx());
        let mut def = StyleDefinition::new(StyleKind::Paragraph, style_id, style_id);
        def.based_on = Some("Normal".to_owned());
        def.r_pr = vec![OoxmlProperty::val("color", color_hex)];
        store
            .apply_style_op(StyleOp::CreateStyle(def))
            .expect("create template style");
        store.package().clone()
    }

    fn local_path_to_file_uri(path: &Path) -> String {
        let s = path.to_string_lossy().replace('\\', "/");
        if s.starts_with('/') {
            format!("file://{s}")
        } else {
            format!("file:///{s}")
        }
    }

    fn create_dir_escape_link(link: &Path, target: &Path) {
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).expect("create unix symlink");
        }
        #[cfg(windows)]
        {
            match std::os::windows::fs::symlink_dir(target, link) {
                Ok(()) => {}
                Err(err)
                    if err.kind() == std::io::ErrorKind::PermissionDenied
                        || err.raw_os_error() == Some(1314) =>
                {
                    let output = std::process::Command::new("cmd")
                        .args(["/C", "mklink", "/J"])
                        .arg(link)
                        .arg(target)
                        .output()
                        .expect("spawn cmd mklink /J");
                    assert!(
                        output.status.success(),
                        "mklink /J failed: stdout={}, stderr={}",
                        String::from_utf8_lossy(&output.stdout),
                        String::from_utf8_lossy(&output.stderr)
                    );
                }
                Err(err) => panic!("unexpected symlink_dir error: {err}"),
            }
        }
    }

    #[test]
    fn update_styles_on_open_blocks_symlink_escape_from_trusted_dir() {
        let mut temp = TempDirGuard::new("symlink_escape");
        let trusted_dir = temp.path().join("trusted");
        let outside_dir = temp.path().join("outside");
        std::fs::create_dir_all(&trusted_dir).expect("create trusted_dir");
        std::fs::create_dir_all(&outside_dir).expect("create outside_dir");

        let secret_tpl = build_template_with_style("SecretOutsideStyle", "AA1122");
        let secret_path = outside_dir.join("secret.dotx");
        std::fs::write(&secret_path, secret_tpl.to_bytes().expect("zip secret"))
            .expect("write secret");

        let link_sub = trusted_dir.join("link_sub");
        create_dir_escape_link(&link_sub, &outside_dir);
        temp.register_link(link_sub.clone());

        let escaped_target_path = link_sub.join("secret.dotx");
        assert!(
            escaped_target_path.exists(),
            "escape link must resolve at OS level"
        );

        let mut doc = OoxmlPackage::new_blank();
        let target_uri = local_path_to_file_uri(&escaped_target_path);
        attach_raw_template_target(&mut doc, &target_uri, true);

        let status =
            inspect_attached_template(&doc, &trusted_dir).expect("attached template status");
        assert_eq!(status.policy, TemplateTargetPolicy::AllowAutoUpdate);
        assert!(status.update_styles_on_open);

        let outcome = apply_attached_template_on_open(
            &mut doc,
            &trusted_dir,
            &ResourceLimits::DEFAULT,
            false,
        )
        .expect("escape check returns Blocked");
        assert!(
            matches!(outcome, TemplateUpdateOutcome::Blocked { .. }),
            "expected Blocked, got {outcome:?}"
        );
        assert!(get_style(&doc, "SecretOutsideStyle").is_none());

        // Even with user_confirmed_local = true, a symlink/junction inside trusted_dir escaping outside must stay Blocked.
        let outcome_confirmed =
            apply_attached_template_on_open(&mut doc, &trusted_dir, &ResourceLimits::DEFAULT, true)
                .expect("escape check with confirmation still Blocked");
        assert!(
            matches!(outcome_confirmed, TemplateUpdateOutcome::Blocked { .. }),
            "expected Blocked even when confirmed, got {outcome_confirmed:?}"
        );
        assert!(get_style(&doc, "SecretOutsideStyle").is_none());

        // Also ensure load_or_default_normal_template blocks a Normal.dotx symlink/junction escape.
        let normal_escape_dir = temp.path().join("normal_trusted");
        std::fs::create_dir_all(&normal_escape_dir).expect("create normal_trusted");
        let normal_link = normal_escape_dir.join("Normal.dotx");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret_path, &normal_link).expect("symlink Normal.dotx");
        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_file(&secret_path, &normal_link).is_err() {
                let link_dir = normal_escape_dir.join("sub");
                create_dir_escape_link(&link_dir, &outside_dir);
                temp.register_link(link_dir);
                let mut cfg = TemplatesConfig::with_dir(&normal_escape_dir);
                cfg.normal_template_filename = r"sub\secret.dotx".to_owned();
                assert!(matches!(
                    load_or_default_normal_template(&cfg, &ResourceLimits::DEFAULT),
                    Err(StoreError::Contract(EngineError::SecurityViolation(_)))
                ));
            } else {
                let cfg = TemplatesConfig::with_dir(&normal_escape_dir);
                assert!(matches!(
                    load_or_default_normal_template(&cfg, &ResourceLimits::DEFAULT),
                    Err(StoreError::Contract(EngineError::SecurityViolation(_)))
                ));
            }
        }
        #[cfg(unix)]
        {
            let cfg = TemplatesConfig::with_dir(&normal_escape_dir);
            assert!(matches!(
                load_or_default_normal_template(&cfg, &ResourceLimits::DEFAULT),
                Err(StoreError::Contract(EngineError::SecurityViolation(_)))
            ));
        }
    }

    #[test]
    fn dotx_open_vs_edit_and_normal_dotx_omission_match_word() {
        let temp = TempDirGuard::new("open_vs_edit");
        let trusted_dir = temp.path().join("Templates");
        std::fs::create_dir_all(&trusted_dir).expect("create Templates dir");

        let normal = embedded_default_normal_dotx();
        assert_eq!(normal.package_kind(), PackageKind::Template);
        for style_id in [
            "Normal",
            "Heading1",
            "Heading2",
            "Heading3",
            "Title",
            "Subtitle",
            "ListParagraph",
            "Hyperlink",
            "TableGrid",
        ] {
            assert!(
                get_style(&normal, style_id).is_some(),
                "embedded Normal.dotx missing standard style `{style_id}`"
            );
        }
        assert_d9_roundtrip(&normal);

        // Missing Normal.dotx falls back to embedded_default_normal_dotx; present Normal.dotx loads from disk.
        let config = TemplatesConfig::with_dir(&trusted_dir);
        let (loaded_default, warnings) =
            load_or_default_normal_template(&config, &ResourceLimits::DEFAULT)
                .expect("load default normal");
        assert!(warnings.is_empty());
        assert_eq!(loaded_default.package_kind(), PackageKind::Template);

        let normal_path = trusted_dir.join("Normal.dotx");
        let from_normal = new_document_from_template(&normal, Some(&normal_path), true)
            .expect("new doc from global Normal.dotx");
        assert_eq!(from_normal.package_kind(), PackageKind::Document);
        assert!(inspect_attached_template(&from_normal, &trusted_dir).is_none());
        assert!(
            from_normal
                .relationships()
                .external_targets()
                .iter()
                .all(|r| r.rel_type != REL_TYPE_ATTACHED_TEMPLATE)
        );
        assert_d9_roundtrip(&from_normal);

        // source_path = None also omits <w:attachedTemplate>.
        let from_none_path =
            new_document_from_template(&normal, None, false).expect("new doc without path");
        assert!(inspect_attached_template(&from_none_path, &trusted_dir).is_none());
        assert_d9_roundtrip(&from_none_path);

        // Corporate .dotx with custom style -> new_document_from_template attaches file:/// rel.
        let corp_store = TreePackageStore::new(build_template_with_style("CorpStyle", "114488"));
        let corp_bytes = corp_store
            .package()
            .to_bytes()
            .expect("serialize corp dotx");
        let corp_path = trusted_dir.join("Corp Memo.dotx");
        std::fs::write(&corp_path, &corp_bytes).expect("write corp dotx");

        let (opened_tpl, open_warnings) =
            open_template_for_editing(&corp_bytes, &ResourceLimits::DEFAULT)
                .expect("open template for editing");
        assert!(open_warnings.is_empty());
        assert_eq!(opened_tpl.package_kind(), PackageKind::Template);
        assert_d9_roundtrip(&opened_tpl);

        let corp_doc = new_document_from_template(&opened_tpl, Some(&corp_path), false)
            .expect("new doc from corp dotx");
        assert_eq!(corp_doc.package_kind(), PackageKind::Document);
        assert!(get_style(&corp_doc, "CorpStyle").is_some());
        let status = inspect_attached_template(&corp_doc, &trusted_dir)
            .expect("corp doc should carry attachedTemplate");
        assert_eq!(status.policy, TemplateTargetPolicy::AllowAutoUpdate);
        assert!(status.raw_target.starts_with("file:///"));
        assert!(status.raw_target.contains("Corp%20Memo.dotx"));
        assert_d9_roundtrip(&corp_doc);

        // Passing PackageKind::Document to new_document_from_template fails with InvalidArgs.
        assert!(matches!(
            new_document_from_template(&corp_doc, Some(&corp_path), false),
            Err(StoreError::InvalidArgs(_))
        ));

        // open_template_for_editing rejects non-template .docx bytes.
        let doc_bytes = corp_doc.to_bytes().expect("serialize docx");
        assert!(open_template_for_editing(&doc_bytes, &ResourceLimits::DEFAULT).is_err());

        // convert_to_template flips main content type to Template and strips <w:attachedTemplate> + rel.
        let converted = convert_to_template(&corp_doc).expect("convert to template");
        assert_eq!(converted.package_kind(), PackageKind::Template);
        assert!(inspect_attached_template(&converted, &trusted_dir).is_none());
        assert!(
            converted
                .relationships()
                .external_targets()
                .iter()
                .all(|r| r.rel_type != REL_TYPE_ATTACHED_TEMPLATE)
        );
        assert_d9_roundtrip(&converted);

        // Custom Normal.dotx on disk overrides embedded default.
        let custom_normal = build_template_with_style("DiskNormalOnly", "223344");
        std::fs::write(&normal_path, custom_normal.to_bytes().expect("zip normal"))
            .expect("write Normal.dotx");
        let (loaded_disk, _) = load_or_default_normal_template(&config, &ResourceLimits::DEFAULT)
            .expect("load disk Normal.dotx");
        assert!(get_style(&loaded_disk, "DiskNormalOnly").is_some());

        let _ = default_templates_dir();
    }

    #[test]
    fn macro_template_lifecycle_preserves_dotm_on_edit_and_strips_vba_for_new_doc_or_dotx() {
        use crate::opc::{CONTENT_TYPE_VBA_PROJECT, REL_TYPE_VBA_PROJECT};
        use crate::package_edit::{ensure_raw_part, has_vba_macros};

        let mut dotm = OoxmlPackage::new_blank_macro_template();
        let vba_id = PartId::new("word/vbaProject.bin").expect("vba part id");
        let main_id = dotm.main_part_id().clone();
        ensure_raw_part(
            &mut dotm,
            vba_id.clone(),
            CONTENT_TYPE_VBA_PROJECT,
            b"\xD0\xCF\x11\xE0DOTM_VBA".to_vec(),
        )
        .expect("attach vba");
        let _ = add_relationship(
            &mut dotm,
            Some(&main_id),
            REL_TYPE_VBA_PROJECT,
            "vbaProject.bin",
            TargetMode::Internal,
        )
        .expect("attach vba rel");
        let dotm_bytes = dotm.to_bytes().expect("serialize dotm");

        let (opened_edit, warnings) =
            open_template_for_editing(&dotm_bytes, &ResourceLimits::DEFAULT).expect("open dotm");
        assert!(warnings.is_empty());
        assert_eq!(opened_edit.package_kind(), PackageKind::MacroTemplate);
        assert!(has_vba_macros(&opened_edit));

        let temp = TempDirGuard::new("dotm_lifecycle");
        let dotm_path = temp.path().join("Corporate.dotm");
        let new_doc = new_document_from_template(&opened_edit, Some(&dotm_path), false)
            .expect("new doc from dotm");
        assert_eq!(new_doc.package_kind(), PackageKind::Document);
        assert!(!has_vba_macros(&new_doc));
        let attached = inspect_attached_template(&new_doc, temp.path())
            .expect("new doc from dotm attaches template");
        assert!(attached.raw_target.contains("Corporate.dotm"));

        let as_dotx = convert_to_template(&opened_edit).expect("convert dotm to dotx");
        assert_eq!(as_dotx.package_kind(), PackageKind::Template);
        assert!(!has_vba_macros(&as_dotx));

        let as_dotm = convert_to_macro_template(&opened_edit).expect("convert to macro template");
        assert_eq!(as_dotm.package_kind(), PackageKind::MacroTemplate);
        assert!(has_vba_macros(&as_dotm));
        assert_eq!(as_dotm.raw_part(&vba_id), Some(b"\xD0\xCF\x11\xE0DOTM_VBA".as_slice()));
    }

    #[test]
    fn attached_template_round_trips_local_file_uri_and_blocks_unc_and_remote_updates() {
        let temp = TempDirGuard::new("trust_gate");
        let trusted_dir = temp.path().join("TrustedTemplates");
        let outside_dir = temp.path().join("Desktop");
        std::fs::create_dir_all(&trusted_dir).expect("create trusted");
        std::fs::create_dir_all(&outside_dir).expect("create outside");

        let trusted_tpl_path = trusted_dir.join("Corp.dotx");
        let outside_tpl_path = outside_dir.join("External.dotx");

        let tpl_v1 = build_template_with_style("CorpAccent", "0055AA");
        let tpl_v2 = {
            let mut s = TreePackageStore::new(tpl_v1.clone());
            s.apply_style_op(StyleOp::ModifyStyle {
                style_id: "CorpAccent".to_owned(),
                patch: StylePatch {
                    r_pr: Some(vec![OoxmlProperty::val("color", "CC2200")]),
                    ..Default::default()
                },
            })
            .expect("modify CorpAccent");
            s.package().clone()
        };
        std::fs::write(&trusted_tpl_path, tpl_v2.to_bytes().expect("zip v2")).expect("write v2");

        let outside_tpl = build_template_with_style("OutsideOnly", "778899");
        std::fs::write(
            &outside_tpl_path,
            outside_tpl.to_bytes().expect("zip outside"),
        )
        .expect("write outside");

        // 0) Document without attachedTemplate returns NoAttachedTemplate.
        let mut blank = OoxmlPackage::new_blank();
        assert_eq!(
            apply_attached_template_on_open(
                &mut blank,
                &trusted_dir,
                &ResourceLimits::DEFAULT,
                false
            )
            .expect("no attached template"),
            TemplateUpdateOutcome::NoAttachedTemplate
        );

        // 1) Local file:/// URI inside trusted_dir survives D9 round-trip verbatim and updates styles on open.
        let mut doc = new_document_from_template(&tpl_v1, Some(&trusted_tpl_path), false)
            .expect("new doc from tpl_v1");
        enable_update_styles_on_open(&mut doc);
        assert_d9_roundtrip(&doc);

        let bytes = doc.to_bytes().expect("serialize");
        let (mut reopened, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let outcome = apply_attached_template_on_open(
            &mut reopened,
            &trusted_dir,
            &ResourceLimits::DEFAULT,
            false,
        )
        .expect("auto update from trusted");
        assert!(matches!(
            outcome,
            TemplateUpdateOutcome::UpdatedFromTemplate { .. }
        ));
        let updated_style = get_style(&reopened, "CorpAccent").expect("CorpAccent present");
        assert!(updated_style.r_pr.iter().any(|p| {
            p.local_name == "color" && p.attributes.get("val").map(String::as_str) == Some("CC2200")
        }));
        assert_d9_roundtrip(&reopened);

        // 2) Outside trusted_dir -> RequiresUserConsent when false, UpdatedFromTemplate when true.
        let mut outside_doc = OoxmlPackage::new_blank();
        attach_raw_template_target(
            &mut outside_doc,
            &local_path_to_file_uri(&outside_tpl_path),
            true,
        );
        let prompt_outcome = apply_attached_template_on_open(
            &mut outside_doc,
            &trusted_dir,
            &ResourceLimits::DEFAULT,
            false,
        )
        .expect("prompt outcome");
        assert!(matches!(
            prompt_outcome,
            TemplateUpdateOutcome::RequiresUserConsent { .. }
        ));
        assert!(get_style(&outside_doc, "OutsideOnly").is_none());

        let confirmed_outcome = apply_attached_template_on_open(
            &mut outside_doc,
            &trusted_dir,
            &ResourceLimits::DEFAULT,
            true,
        )
        .expect("confirmed outcome");
        assert!(matches!(
            confirmed_outcome,
            TemplateUpdateOutcome::UpdatedFromTemplate { .. }
        ));
        assert!(get_style(&outside_doc, "OutsideOnly").is_some());

        // 3) UNC and HTTPS targets are immediately Blocked even when user_confirmed_local = true.
        for hostile_target in [
            r"\\evil\share\a.dotx",
            "https://evil.example/a.dotx",
            "file://evil-smb/share/a.dotx",
        ] {
            let mut hostile_doc = OoxmlPackage::new_blank();
            attach_raw_template_target(&mut hostile_doc, hostile_target, true);
            assert_d9_roundtrip(&hostile_doc);
            let blocked = apply_attached_template_on_open(
                &mut hostile_doc,
                &trusted_dir,
                &ResourceLimits::DEFAULT,
                true,
            )
            .expect("hostile target returns Blocked");
            assert!(
                matches!(blocked, TemplateUpdateOutcome::Blocked { .. }),
                "expected Blocked for `{hostile_target}`, got {blocked:?}"
            );
        }

        // 4) Missing updateStylesOnOpen skips update without reading disk.
        let mut disabled_doc =
            new_document_from_template(&tpl_v1, Some(&trusted_tpl_path), false).unwrap();
        let disabled_outcome = apply_attached_template_on_open(
            &mut disabled_doc,
            &trusted_dir,
            &ResourceLimits::DEFAULT,
            false,
        )
        .expect("disabled outcome");
        assert_eq!(disabled_outcome, TemplateUpdateOutcome::UpdateDisabled);

        // 5) Encrypted/invalid external template fails cleanly on open.
        let bad_tpl_path = trusted_dir.join("Corrupt.dotx");
        std::fs::write(
            &bad_tpl_path,
            [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1],
        )
        .expect("write OLE2 header");
        let mut bad_doc = OoxmlPackage::new_blank();
        attach_raw_template_target(&mut bad_doc, &local_path_to_file_uri(&bad_tpl_path), true);
        let err = apply_attached_template_on_open(
            &mut bad_doc,
            &trusted_dir,
            &ResourceLimits::DEFAULT,
            false,
        )
        .expect_err("encrypted template must fail");
        assert!(matches!(
            err,
            StoreError::Contract(EngineError::EncryptedDocumentUnsupported)
        ));

        // 6) Default-namespace <settings xmlns="..."> binds xmlns:r cleanly when attaching template.
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let doc_xml =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let default_settings_xml = format!(
            r#"<settings xmlns="{WML_NS}"><zoom xmlns:w="{WML_NS}" w:percent="100"/></settings>"#
        );
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
            (
                "word/settings.xml".to_owned(),
                default_settings_xml.as_bytes(),
            ),
        ])
        .unwrap();
        let (mut default_ns_pkg, _) =
            OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).unwrap();
        attach_raw_template_target(
            &mut default_ns_pkg,
            &local_path_to_file_uri(&trusted_tpl_path),
            true,
        );
        let settings_id = settings_part_id(&default_ns_pkg).expect("settings id");
        let settings_root = &default_ns_pkg.part(&settings_id).unwrap().root;
        assert!(
            settings_root
                .namespace_bindings()
                .iter()
                .any(|b| b.prefix == "r" && b.namespace == XmlNamespace::Rels),
            "xmlns:r must be bound on <settings> root"
        );
        assert_d9_roundtrip(&default_ns_pkg);
    }

    #[test]
    fn default_templates_dir_resolves_rocx_templates_across_platforms() {
        use std::ffi::OsString;

        assert_eq!(default_templates_dir_with_env(|_| None), None);
        assert_eq!(
            default_templates_dir_with_env(|_| Some(OsString::new())),
            None
        );

        let expected_suffix = Path::new("Rocx").join("Templates");
        if let Some(host_dir) = default_templates_dir() {
            assert!(
                host_dir.ends_with(&expected_suffix),
                "expected `{}` to end with `{}`",
                host_dir.display(),
                expected_suffix.display()
            );
        }

        #[cfg(target_os = "windows")]
        {
            let from_appdata = default_templates_dir_with_env(|k| match k {
                "APPDATA" => Some(OsString::from(r"C:\Users\alice\AppData\Roaming")),
                "USERPROFILE" => Some(OsString::from(r"C:\Users\ignored")),
                _ => None,
            })
            .expect("APPDATA resolves");
            assert_eq!(
                from_appdata,
                PathBuf::from(r"C:\Users\alice\AppData\Roaming\Rocx\Templates")
            );

            let from_userprofile = default_templates_dir_with_env(|k| match k {
                "APPDATA" => Some(OsString::new()),
                "USERPROFILE" => Some(OsString::from(r"C:\Users\alice")),
                _ => None,
            })
            .expect("USERPROFILE fallback resolves");
            assert_eq!(
                from_userprofile,
                PathBuf::from(r"C:\Users\alice\AppData\Roaming\Rocx\Templates")
            );
        }

        #[cfg(target_os = "macos")]
        {
            let mac = default_templates_dir_with_env(|k| {
                (k == "HOME").then(|| OsString::from("/Users/alice"))
            })
            .expect("HOME resolves");
            assert_eq!(
                mac,
                PathBuf::from("/Users/alice/Library/Application Support/Rocx/Templates")
            );
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let xdg = default_templates_dir_with_env(|k| match k {
                "XDG_DATA_HOME" => Some(OsString::from("/home/alice/.xdg-data")),
                "HOME" => Some(OsString::from("/home/ignored")),
                _ => None,
            })
            .expect("XDG_DATA_HOME resolves");
            assert_eq!(xdg, PathBuf::from("/home/alice/.xdg-data/Rocx/Templates"));

            let home_fallback = default_templates_dir_with_env(|k| match k {
                "XDG_DATA_HOME" => Some(OsString::new()),
                "HOME" => Some(OsString::from("/home/alice")),
                _ => None,
            })
            .expect("HOME fallback resolves");
            assert_eq!(
                home_fallback,
                PathBuf::from("/home/alice/.local/share/Rocx/Templates")
            );
        }
    }

    #[test]
    fn apply_template_styles_and_page_setup_updates_pg_sz_doc_defaults_and_attached_rel() {
        let dir = TempDirGuard::new("apply_tpl_pg_sz");
        let en_tpl = super::embedded_default_normal_dotx_for_lang("en-US");
        let mut doc = new_document_from_template(&en_tpl, None, true).expect("blank en-US doc");

        let de_tpl = super::embedded_default_normal_dotx_for_lang("de");
        let de_path = dir.path().join("de").join("Normal.dotx");
        std::fs::create_dir_all(de_path.parent().unwrap()).unwrap();
        std::fs::write(&de_path, de_tpl.to_bytes().unwrap()).unwrap();

        let report =
            super::apply_template_styles_and_page_setup(&mut doc, &de_tpl, Some(&de_path), true)
                .expect("apply template styles and page setup");
        assert!(report.imported_doc_defaults);
        doc.validate_invariants().expect("doc invariants valid");

        let body = doc.main_part().root.children[0].as_element().expect("body");
        let sect = crate::styles::model::find_wml_child(body, "sectPr").expect("sectPr");
        let pg_sz = crate::styles::model::find_wml_child(sect, "pgSz").expect("pgSz");
        assert_eq!(pg_sz.wml_attr("w"), Some("11906"));
        assert_eq!(pg_sz.wml_attr("h"), Some("16838"));

        let attached = inspect_attached_template(&doc, dir.path()).expect("attached template");
        assert_eq!(attached.policy, TemplateTargetPolicy::AllowAutoUpdate);
        assert!(attached.raw_target.contains("de/Normal.dotx"));
    }

    fn build_master_with_subdoc_tracking_comments_and_people() -> OoxmlPackage {
        use crate::namespaces::RELS_NS;
        use crate::opc::{
            CONTENT_TYPE_COMMENTS, CONTENT_TYPE_PEOPLE, CONTENT_TYPE_THEME, REL_TYPE_COMMENTS,
            REL_TYPE_PEOPLE, REL_TYPE_SUBDOCUMENT, REL_TYPE_THEME,
        };

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>
                <Override PartName="/word/people.xml" ContentType="{CONTENT_TYPE_PEOPLE}"/>
                <Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>
                <Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>
                <Relationship Id="rId3" Type="{REL_TYPE_PEOPLE}" Target="people.xml"/>
                <Relationship Id="rId4" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/>
                <Relationship Id="rId5" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/>
                <Relationship Id="rId6" Type="{REL_TYPE_SUBDOCUMENT}" Target="chapters/ch1.docx" TargetMode="External"/>
            </Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
                <w:body>
                    <w:p>
                        <w:pPr><w:pStyle w:val="Normal"/></w:pPr>
                        <w:r><w:t>Body text</w:t><w:commentReference w:id="5"/></w:r>
                        <w:ins w:id="1" w:author="Alice" w:date="2026-01-01T00:00:00Z"><w:r><w:t>Added</w:t></w:r></w:ins>
                    </w:p>
                    <w:p><w:subDoc r:id="rId6"/></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="22"/></w:rPr></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="SharedHeading"><w:name w:val="SharedHeading"/><w:rPr><w:color w:val="111111"/></w:rPr></w:style>
            </w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
        let comments = format!(
            r#"<w:comments xmlns:w="{WML_NS}" xmlns:w14="http://schemas.microsoft.com/office/word/2010/wordml">
                <w:comment w:id="5" w:author="Alice"><w:p w14:paraId="55550001"><w:r><w:t>Review note</w:t></w:r></w:p></w:comment>
            </w:comments>"#
        );
        let people = r#"<w15:people xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:person w15:author="Alice"/></w15:people>"#;
        let theme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="OldDocTheme"><a:themeElements/></a:theme>"#;

        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/people.xml".to_owned(), people.as_bytes()),
            ("word/comments.xml".to_owned(), comments.as_bytes()),
            ("word/theme/theme1.xml".to_owned(), theme.as_bytes()),
        ])
        .unwrap();
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    }

    fn build_source_with_theme_and_style(
        kind: PackageKind,
        theme_name: &str,
        style_id: &str,
        color_hex: &str,
        pg_w: i32,
        pg_h: i32,
    ) -> OoxmlPackage {
        use crate::opc::{CONTENT_TYPE_THEME, REL_TYPE_THEME};

        let main_ct = kind.main_content_type();
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{main_ct}"/>
                <Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/>
                <Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}">
                <Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/>
                <Relationship Id="rId2" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/>
            </Relationships>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p><w:r><w:t>Source</w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="{pg_w}" w:h="{pg_h}"/></w:sectPr>
                </w:body>
            </w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
                <w:docDefaults><w:rPrDefault><w:rPr><w:sz w:val="24"/></w:rPr></w:rPrDefault></w:docDefaults>
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
                <w:style w:type="paragraph" w:styleId="{style_id}"><w:name w:val="{style_id}"/><w:rPr><w:color w:val="{color_hex}"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="BrandAccent"><w:name w:val="BrandAccent"/><w:rPr><w:color w:val="AA00BB"/></w:rPr></w:style>
            </w:styles>"#
        );
        let theme = format!(
            r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="{theme_name}"><a:themeElements/></a:theme>"#
        );

        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/theme/theme1.xml".to_owned(), theme.as_bytes()),
        ])
        .unwrap();
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    }

    fn theme_name_in_package(pkg: &OoxmlPackage) -> Option<String> {
        let rel = pkg
            .relationships()
            .for_owner(Some(pkg.main_part_id()))
            .iter()
            .find(|r| r.rel_type == crate::opc::REL_TYPE_THEME && r.target_mode == TargetMode::Internal)?;
        let part_id = rel.resolved_target.as_ref()?;
        let part = pkg.part(part_id)?;
        part.root
            .attr(&XmlNamespace::None, "name")
            .map(str::to_owned)
    }

    fn settings_has_child(pkg: &OoxmlPackage, local_name: &str) -> bool {
        let Some(settings_id) = settings_part_id(pkg) else {
            return false;
        };
        let Some(part) = pkg.part(&settings_id) else {
            return false;
        };
        part.root
            .children
            .iter()
            .filter_map(crate::tree::OoxmlNode::as_element)
            .any(|e| e.is_wml(local_name))
    }

    #[test]
    fn template_apply_options_defaults_match_specification() {
        let opts = super::TemplateApplyOptions::default();
        assert!(opts.overwrite_existing_styles);
        assert!(opts.import_doc_defaults);
        assert!(opts.copy_theme);
        assert!(!opts.apply_page_setup);
        assert!(opts.attach_template_rel);
        assert_eq!(opts.update_styles_on_open, None);
    }

    #[test]
    fn apply_template_package_with_options_dotx_updates_styles_theme_page_setup_and_preserves_subdoc_tracking_comments_people() {
        let dir = TempDirGuard::new("apply_dotx_with_opts");
        let tpl = build_source_with_theme_and_style(
            PackageKind::Template,
            "CorporateTheme",
            "SharedHeading",
            "224466",
            11906,
            16838,
        );
        let tpl_path = dir.path().join("Corporate.dotx");
        std::fs::write(&tpl_path, tpl.to_bytes().unwrap()).unwrap();

        let mut doc = build_master_with_subdoc_tracking_comments_and_people();
        let opts = super::TemplateApplyOptions {
            overwrite_existing_styles: true,
            import_doc_defaults: true,
            copy_theme: true,
            apply_page_setup: true,
            attach_template_rel: true,
            update_styles_on_open: Some(true),
        };

        let report =
            super::apply_template_package_with_options(&mut doc, &tpl, Some(&tpl_path), &opts)
                .expect("apply dotx with options");
        assert!(report.imported_doc_defaults);
        assert!(
            report
                .imported_style_ids
                .iter()
                .any(|id| id == "SharedHeading")
        );
        assert!(report.imported_style_ids.iter().any(|id| id == "BrandAccent"));
        doc.validate_invariants().expect("doc invariants valid");
        assert_d9_roundtrip(&doc);

        // Style overwritten & new style added.
        let shared = get_style(&doc, "SharedHeading").expect("SharedHeading present");
        assert!(
            shared
                .r_pr
                .iter()
                .any(|p| p.local_name == "color" && p.attributes.get("val").map(String::as_str) == Some("224466"))
        );
        assert!(get_style(&doc, "BrandAccent").is_some());

        // Theme replaced without leaving orphaned theme parts.
        assert_eq!(theme_name_in_package(&doc).as_deref(), Some("CorporateTheme"));
        let theme_part_count = doc
            .parts()
            .values()
            .filter(|p| p.content_type == crate::opc::CONTENT_TYPE_THEME)
            .count();
        assert_eq!(theme_part_count, 1);

        // Page setup updated.
        let body = doc.main_part().root.children[0].as_element().expect("body");
        let sect = crate::styles::model::find_wml_child(body, "sectPr").expect("sectPr");
        let pg_sz = crate::styles::model::find_wml_child(sect, "pgSz").expect("pgSz");
        assert_eq!(pg_sz.wml_attr("w"), Some("11906"));
        assert_eq!(pg_sz.wml_attr("h"), Some("16838"));

        // Attached template & updateStylesOnOpen written while preserving trackRevisions.
        let attached = inspect_attached_template(&doc, dir.path()).expect("attachedTemplate");
        assert_eq!(attached.policy, TemplateTargetPolicy::AllowAutoUpdate);
        assert!(attached.update_styles_on_open);
        assert!(settings_has_child(&doc, "trackRevisions"));
        assert!(settings_has_child(&doc, "updateStylesOnOpen"));

        // Preserves <w:subDoc>, tracked <w:ins>, word/comments.xml, and word/people.xml.
        let serialized_doc = crate::serialize::serialize_ooxml_part(doc.main_part()).unwrap();
        let doc_xml = std::str::from_utf8(&serialized_doc).unwrap();
        assert!(doc_xml.contains("<w:subDoc"));
        assert!(doc_xml.contains("<w:ins"));
        assert!(doc_xml.contains("Added"));

        let subdoc_rels: Vec<_> = doc
            .relationships()
            .for_owner(Some(doc.main_part_id()))
            .iter()
            .filter(|r| r.rel_type == crate::opc::REL_TYPE_SUBDOCUMENT)
            .collect();
        assert_eq!(subdoc_rels.len(), 1);
        assert_eq!(subdoc_rels[0].raw_target, "chapters/ch1.docx");

        let comments_id = rocx_contracts::PartId::new("word/comments.xml").unwrap();
        let people_id = rocx_contracts::PartId::new("word/people.xml").unwrap();
        assert!(doc.part(&comments_id).is_some());
        assert!(doc.part(&people_id).is_some());
    }

    #[test]
    fn apply_template_package_with_options_master_docx_copies_styles_and_theme_without_attaching_docx() {
        let dir = TempDirGuard::new("sync_master_docx");
        let master = build_source_with_theme_and_style(
            PackageKind::Document,
            "MasterTheme",
            "SharedHeading",
            "CC3300",
            11906,
            16838,
        );
        let master_path = dir.path().join("Master.docx");
        std::fs::write(&master_path, master.to_bytes().unwrap()).unwrap();

        let mut doc = build_master_with_subdoc_tracking_comments_and_people();
        let opts = super::TemplateApplyOptions {
            overwrite_existing_styles: true,
            import_doc_defaults: true,
            copy_theme: true,
            apply_page_setup: false,
            attach_template_rel: true,
            update_styles_on_open: None,
        };

        super::apply_template_package_with_options(&mut doc, &master, Some(&master_path), &opts)
            .expect("sync from master docx");
        doc.validate_invariants().expect("doc invariants valid");
        assert_d9_roundtrip(&doc);

        let shared = get_style(&doc, "SharedHeading").expect("SharedHeading overwritten");
        assert!(
            shared
                .r_pr
                .iter()
                .any(|p| p.local_name == "color" && p.attributes.get("val").map(String::as_str) == Some("CC3300"))
        );
        assert_eq!(theme_name_in_package(&doc).as_deref(), Some("MasterTheme"));
        // .docx source must NOT be attached as <w:attachedTemplate>.
        assert!(inspect_attached_template(&doc, dir.path()).is_none());
        assert!(!settings_has_child(&doc, "attachedTemplate"));
        // apply_page_setup == false keeps original Letter page size.
        let body = doc.main_part().root.children[0].as_element().expect("body");
        let sect = crate::styles::model::find_wml_child(body, "sectPr").expect("sectPr");
        let pg_sz = crate::styles::model::find_wml_child(sect, "pgSz").expect("pgSz");
        assert_eq!(pg_sz.wml_attr("w"), Some("12240"));
        assert_eq!(pg_sz.wml_attr("h"), Some("15840"));
    }

    #[test]
    fn apply_template_package_with_options_toggle_combinations_respect_overwrite_theme_and_strip_update_on_open() {
        let dir = TempDirGuard::new("toggle_combos");
        let tpl = build_source_with_theme_and_style(
            PackageKind::Template,
            "NewThemeShouldNotCopy",
            "SharedHeading",
            "998877",
            11906,
            16838,
        );
        let tpl_path = dir.path().join("Toggle.dotx");
        std::fs::write(&tpl_path, tpl.to_bytes().unwrap()).unwrap();

        let mut doc = build_master_with_subdoc_tracking_comments_and_people();
        enable_update_styles_on_open(&mut doc);
        assert!(settings_has_child(&doc, "updateStylesOnOpen"));

        let opts = super::TemplateApplyOptions {
            overwrite_existing_styles: false,
            import_doc_defaults: false,
            copy_theme: false,
            apply_page_setup: false,
            attach_template_rel: false,
            update_styles_on_open: Some(false),
        };

        let report =
            super::apply_template_package_with_options(&mut doc, &tpl, Some(&tpl_path), &opts)
                .expect("apply with toggles off");
        doc.validate_invariants().expect("doc invariants valid");
        assert_d9_roundtrip(&doc);

        assert!(!report.imported_doc_defaults);
        assert!(
            report
                .skipped_style_ids
                .iter()
                .any(|id| id == "SharedHeading")
        );
        assert!(report.imported_style_ids.iter().any(|id| id == "BrandAccent"));

        // Existing SharedHeading keeps original color 111111.
        let shared = get_style(&doc, "SharedHeading").expect("SharedHeading kept");
        assert!(
            shared
                .r_pr
                .iter()
                .any(|p| p.local_name == "color" && p.attributes.get("val").map(String::as_str) == Some("111111"))
        );

        // copy_theme = false keeps OldDocTheme.
        assert_eq!(theme_name_in_package(&doc).as_deref(), Some("OldDocTheme"));

        // attach_template_rel = false does not attach template.
        assert!(inspect_attached_template(&doc, dir.path()).is_none());

        // update_styles_on_open = Some(false) removes <w:updateStylesOnOpen/> while keeping <w:trackRevisions/>.
        assert!(!settings_has_child(&doc, "updateStylesOnOpen"));
        assert!(settings_has_child(&doc, "trackRevisions"));
    }

    #[test]
    fn copy_theme_part_adds_missing_theme_copies_nested_rels_and_cleans_stale_targets() {
        use crate::opc::{CONTENT_TYPE_THEME, REL_TYPE_IMAGE, REL_TYPE_THEME};

        let mut target = OoxmlPackage::new_blank();
        // Source with theme + nested image relationship on theme1.xml.
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Default Extension="png" ContentType="image/png"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
                <Override PartName="/word/theme/theme1.xml" ContentType="{CONTENT_TYPE_THEME}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_THEME}" Target="theme/theme1.xml"/></Relationships>"#
        );
        let theme_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_IMAGE}" Target="../media/theme_bg.png"/></Relationships>"#
        );
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let theme = r#"<a:theme xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" name="ImgTheme"><a:themeElements/></a:theme>"#;
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/theme/_rels/theme1.xml.rels".to_owned(), theme_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
            ("word/theme/theme1.xml".to_owned(), theme.as_bytes()),
            ("word/media/theme_bg.png".to_owned(), b"png-bytes"),
        ])
        .unwrap();
        let source_with_img = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;

        // 1) Target has no theme initially -> copies theme1.xml + theme_bg.png.
        let touched = super::copy_theme_part(&source_with_img, &mut target).expect("copy theme");
        assert!(
            touched
                .iter()
                .any(|p| p.as_str() == "word/theme/theme1.xml")
        );
        target.validate_invariants().expect("target valid after add");
        assert_eq!(theme_name_in_package(&target).as_deref(), Some("ImgTheme"));
        let bg_id = rocx_contracts::PartId::new("word/media/theme_bg.png").unwrap();
        assert_eq!(target.raw_part(&bg_id), Some(b"png-bytes".as_slice()));

        // 2) Replace with a theme that has NO child relationships -> stale theme_bg.png removed cleanly.
        let plain_theme_source = build_source_with_theme_and_style(
            PackageKind::Template,
            "PlainTheme",
            "Normal",
            "000000",
            12240,
            15840,
        );
        super::copy_theme_part(&plain_theme_source, &mut target).expect("replace with plain theme");
        target
            .validate_invariants()
            .expect("target valid after replace");
        assert_eq!(theme_name_in_package(&target).as_deref(), Some("PlainTheme"));
        assert!(target.raw_part(&bg_id).is_none());

        // 3) Source without theme is a no-op.
        let blank_no_theme = OoxmlPackage::new_blank();
        let noop_touched = super::copy_theme_part(&blank_no_theme, &mut target).expect("noop");
        assert!(noop_touched.is_empty());
        assert_eq!(theme_name_in_package(&target).as_deref(), Some("PlainTheme"));
    }

    #[test]
    fn set_update_styles_on_open_handles_absent_and_present_settings_without_clobbering() {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}">
                <Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/>
                <Default Extension="xml" ContentType="application/xml"/>
                <Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/>
            </Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc.as_bytes()),
        ])
        .unwrap();
        let mut no_settings = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0;
        assert!(settings_part_id(&no_settings).is_none());

        // Disabling when word/settings.xml does not exist must not create word/settings.xml.
        let _ =
            super::set_update_styles_on_open(&mut no_settings, false).expect("disable on absent");
        assert!(settings_part_id(&no_settings).is_none());

        // Enabling creates word/settings.xml and sets <w:updateStylesOnOpen/>.
        let settings_id =
            super::set_update_styles_on_open(&mut no_settings, true).expect("enable");
        assert!(no_settings.part(&settings_id).is_some());
        assert!(settings_has_child(&no_settings, "updateStylesOnOpen"));
        no_settings.validate_invariants().expect("valid after enable");

        // Preserve sibling settings elements when toggling updateStylesOnOpen on and off.
        let mut rich = build_master_with_subdoc_tracking_comments_and_people();
        let _ = super::set_update_styles_on_open(&mut rich, true).expect("enable on rich");
        assert!(settings_has_child(&rich, "updateStylesOnOpen"));
        assert!(settings_has_child(&rich, "trackRevisions"));

        let _ = super::set_update_styles_on_open(&mut rich, false).expect("disable on rich");
        assert!(!settings_has_child(&rich, "updateStylesOnOpen"));
        assert!(settings_has_child(&rich, "trackRevisions"));
        rich.validate_invariants().expect("rich valid after disable");
    }
}
