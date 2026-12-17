use std::collections::BTreeSet;

use rocx_contracts::{PartId, ResourceLimits};

use crate::opc::PackageKind;
use crate::package::OoxmlPackage;
use crate::styles::model::find_wml_child;
use crate::templates::{new_document_from_template, open_template_for_editing};

use super::strings::locale_strings_for_folder;
use super::{
    GALLERY_LANGUAGE_TAGS, GalleryTemplateId, build_gallery_template_dotx,
    build_gallery_template_dotx_bytes, gallery_template_metadata_by_filename,
    gallery_templates_for_lang, normalize_gallery_lang_folder,
};

fn is_safe_file_stem(stem: &str) -> bool {
    !stem.is_empty()
        && !stem.eq_ignore_ascii_case("Normal")
        && stem.trim() == stem
        && !stem.ends_with('.')
        && !stem
            .chars()
            .any(|c| matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'))
}

#[test]
fn gallery_normalization_and_slug_lookup_work() {
    assert_eq!(GALLERY_LANGUAGE_TAGS.len(), 16);
    assert_eq!(GalleryTemplateId::ALL.len(), 10);

    assert_eq!(normalize_gallery_lang_folder("en-US"), "en");
    assert_eq!(normalize_gallery_lang_folder("en"), "en");
    assert_eq!(normalize_gallery_lang_folder("en-GB"), "en-GB");
    assert_eq!(normalize_gallery_lang_folder("en_GB.UTF-8"), "en-GB");
    assert_eq!(normalize_gallery_lang_folder("de-AT"), "de");
    assert_eq!(normalize_gallery_lang_folder("iw-IL"), "he");
    assert_eq!(normalize_gallery_lang_folder("in-ID"), "id");
    assert_eq!(normalize_gallery_lang_folder("ko_KR.UTF-8"), "ko");
    assert_eq!(normalize_gallery_lang_folder("pt"), "pt-BR");
    assert_eq!(normalize_gallery_lang_folder("zh-Hans"), "zh-CN");
    assert_eq!(normalize_gallery_lang_folder(""), "en");
    assert_eq!(normalize_gallery_lang_folder("xx-YY"), "en");

    for id in GalleryTemplateId::ALL {
        assert_eq!(GalleryTemplateId::from_slug(id.slug()), Some(id));
    }
    assert_eq!(GalleryTemplateId::from_slug("unknown-template"), None);
}

#[test]
fn all_16_locale_packs_have_unique_safe_stems_and_no_forbidden_terms() {
    for tag in GALLERY_LANGUAGE_TAGS {
        let copy = locale_strings_for_folder(tag);
        assert_eq!(copy.locale, tag);
        assert!(!copy.ooxml_lang.is_empty());

        let specs = gallery_templates_for_lang(tag);
        assert_eq!(specs.len(), 10);

        let mut stems = BTreeSet::new();
        for spec in &specs {
            assert!(
                is_safe_file_stem(&spec.file_stem),
                "unsafe stem `{}` in `{tag}`",
                spec.file_stem
            );
            assert!(
                stems.insert(spec.file_stem.to_lowercase()),
                "duplicate stem `{}` in `{tag}`",
                spec.file_stem
            );
            assert!(!spec.title.trim().is_empty());
            assert!(!spec.category.trim().is_empty());
            assert!(!spec.format_label.trim().is_empty());

            let meta =
                gallery_template_metadata_by_filename(tag, &spec.file_name.to_ascii_lowercase());
            assert_eq!(meta.map(|m| m.id), Some(spec.id));
        }
        assert!(gallery_template_metadata_by_filename(tag, "CustomUser.dotx").is_none());
    }
}

fn check_template_geometry(pkg: &OoxmlPackage, id: GalleryTemplateId, is_us: bool) {
    // Check page size & orientation in trailing sectPr.
    let body = pkg.main_part().root.children[0].as_element().expect("body");
    let sect = find_wml_child(body, "sectPr").expect("sectPr");
    let pg_sz = find_wml_child(sect, "pgSz").expect("pgSz");
    let (exp_w, exp_h, exp_orient) = match id {
        GalleryTemplateId::EventFlyer if is_us => ("7920", "12240", None),
        GalleryTemplateId::EventFlyer => ("8391", "11906", None),
        GalleryTemplateId::ProjectProposal if is_us => ("10440", "15120", None),
        GalleryTemplateId::ProjectProposal => ("9979", "14173", None),
        GalleryTemplateId::AwardCertificate if is_us => ("15840", "12240", Some("landscape")),
        GalleryTemplateId::AwardCertificate => ("16838", "11906", Some("landscape")),
        _ if is_us => ("12240", "15840", None),
        _ => ("11906", "16838", None),
    };
    assert_eq!(pg_sz.wml_attr("w"), Some(exp_w));
    assert_eq!(pg_sz.wml_attr("h"), Some(exp_h));
    assert_eq!(pg_sz.wml_attr("orient"), exp_orient);

    // Check archetype-specific structural features.
    match id {
        GalleryTemplateId::AwardCertificate => {
            assert!(find_wml_child(sect, "pgBorders").is_some());
        }
        GalleryTemplateId::Newsletter => {
            let cols = find_wml_child(sect, "cols").expect("cols");
            assert_eq!(cols.wml_attr("num"), Some("2"));
            assert_eq!(cols.wml_attr("sep"), Some("1"));
        }
        GalleryTemplateId::ExecutiveReport => {
            assert!(find_wml_child(sect, "titlePg").is_some());
            assert!(
                pkg.part(&PartId::new("word/header1.xml").unwrap())
                    .is_some()
            );
            assert!(
                pkg.part(&PartId::new("word/footer1.xml").unwrap())
                    .is_some()
            );
        }
        GalleryTemplateId::MeetingMinutes
        | GalleryTemplateId::EventFlyer
        | GalleryTemplateId::ProjectProposal => {
            assert!(
                pkg.part(&PartId::new("word/numbering.xml").unwrap())
                    .is_some()
            );
        }
        _ => {}
    }
}

#[test]
fn all_160_dotx_templates_build_deterministically_validate_and_instantiate() {
    for tag in GALLERY_LANGUAGE_TAGS {
        let specs = gallery_templates_for_lang(tag);
        let is_us = tag == "en";
        let is_rtl = matches!(tag, "ar" | "he");
        let is_cjk = matches!(tag, "ja" | "ko" | "zh-CN");
        let is_cs = is_rtl || tag == "hi";

        for spec in specs {
            let bytes_a =
                build_gallery_template_dotx_bytes(spec.id, tag).expect("template bytes a");
            let bytes_b =
                build_gallery_template_dotx_bytes(spec.id, tag).expect("template bytes b");
            assert_eq!(
                bytes_a, bytes_b,
                "template `{tag}/{}` must be deterministic",
                spec.file_name
            );

            let (pkg, warnings) = OoxmlPackage::from_bytes(&bytes_a, &ResourceLimits::DEFAULT)
                .expect("OoxmlPackage::from_bytes");
            assert!(
                warnings.is_empty(),
                "unexpected warnings for `{tag}/{}`: {warnings:?}",
                spec.file_name
            );
            assert_eq!(pkg.package_kind(), PackageKind::Template);
            pkg.validate_invariants().expect("validate invariants");

            let (edit_pkg, edit_warnings) =
                open_template_for_editing(&bytes_a, &ResourceLimits::DEFAULT)
                    .expect("open_template_for_editing");
            assert!(edit_warnings.is_empty());
            assert_eq!(edit_pkg.package_kind(), PackageKind::Template);

            let doc_pkg =
                new_document_from_template(&pkg, None, false).expect("new_document_from_template");
            assert_eq!(doc_pkg.package_kind(), PackageKind::Document);
            doc_pkg.validate_invariants().expect("doc invariants");

            // Check theme part presence.
            assert!(
                pkg.part(&PartId::new("word/theme/theme1.xml").unwrap())
                    .is_some(),
                "missing theme1.xml in `{tag}/{}`",
                spec.file_name
            );

            check_template_geometry(&pkg, spec.id, is_us);

            // Check language and script defaults in word/styles.xml.
            let styles = pkg
                .part(&PartId::new("word/styles.xml").unwrap())
                .expect("styles");
            let dd = find_wml_child(&styles.root, "docDefaults").expect("docDefaults");
            let rpr = find_wml_child(find_wml_child(dd, "rPrDefault").expect("rPrDefault"), "rPr")
                .expect("rPr");
            let lang = find_wml_child(rpr, "lang").expect("lang");
            assert_eq!(lang.wml_attr("eastAsia").is_some(), is_cjk);
            assert_eq!(lang.wml_attr("bidi").is_some(), is_cs);

            let ppr = find_wml_child(find_wml_child(dd, "pPrDefault").expect("pPrDefault"), "pPr")
                .expect("pPr");
            assert_eq!(find_wml_child(ppr, "bidi").is_some(), is_rtl);
        }
    }

    // Smoke-check build_gallery_template_dotx wrapper.
    let pkg = build_gallery_template_dotx(GalleryTemplateId::ModernResume, "en-US");
    assert_eq!(pkg.package_kind(), PackageKind::Template);
}
