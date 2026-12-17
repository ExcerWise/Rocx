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
        let root =
            std::env::temp_dir().join(format!("rust_docx_{prefix}_{}_{}", std::process::id(), seq));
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
    upsert_settings_element(pkg, "updateStylesOnOpen", Some(elem)).expect("set updateStylesOnOpen");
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
    upsert_settings_element(pkg, "attachedTemplate", Some(elem)).expect("insert attachedTemplate");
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
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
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
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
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
        .find(|r| {
            r.rel_type == crate::opc::REL_TYPE_THEME && r.target_mode == TargetMode::Internal
        })?;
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

mod styles_open_blocks;
