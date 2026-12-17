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

mod copy_theme_part;
#[cfg(test)]
use self::copy_theme_part::default_templates_dir_with_env;
pub(crate) use self::copy_theme_part::strip_attached_template;
use self::copy_theme_part::{
    attach_template_relationship, canonicalize_inside_trusted_dir, push_unique_part,
    read_template_file_bounded,
};
pub use self::copy_theme_part::{
    copy_theme_part, default_templates_dir, load_or_default_normal_template,
    load_or_default_normal_template_for_lang, set_update_styles_on_open,
};

mod template;
pub use self::template::{
    apply_attached_template_on_open, apply_template_package_with_options,
    apply_template_styles_and_page_setup, convert_to_macro_template, convert_to_template,
    inspect_attached_template, new_document_from_template, open_template_for_editing,
};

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

#[cfg(test)]
mod tests;
