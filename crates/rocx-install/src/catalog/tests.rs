use std::collections::BTreeSet;

use rocx_io::FormatRegistry;

use super::{
    ASSOCIATION_CATALOG, AssociationGroup, AssociationPreset, AssociationSelection,
    InstallIdentity, spec_for_format, spec_for_token,
};

#[test]
fn catalog_covers_every_builtin_importer_with_valid_metadata() {
    let registry = FormatRegistry::with_builtin_codecs();
    let builtin_importers: BTreeSet<_> = registry.importer_formats().cloned().collect();
    let catalog_formats: BTreeSet<_> = ASSOCIATION_CATALOG
        .iter()
        .map(|s| s.format.clone())
        .collect();

    assert_eq!(catalog_formats, builtin_importers);
    assert_eq!(ASSOCIATION_CATALOG.len(), 15);

    let mut seen_ids = BTreeSet::new();
    let mut seen_exts = BTreeSet::new();
    let mut seen_prog_ids = BTreeSet::new();
    for spec in ASSOCIATION_CATALOG {
        assert!(seen_ids.insert(spec.id), "duplicate id {}", spec.id);
        assert!(!spec.extensions.is_empty());
        assert!(!spec.mime_types.is_empty());
        assert!(!spec.macos_utis.is_empty());
        assert!(seen_prog_ids.insert(spec.windows_prog_id_suffix));
        for ext in spec.extensions {
            assert!(!ext.starts_with('.'));
            assert!(seen_exts.insert(*ext), "duplicate ext {ext}");
        }
        assert_eq!(spec_for_format(&spec.format).map(|s| s.id), Some(spec.id));
        assert_eq!(spec_for_token(spec.id).map(|s| s.id), Some(spec.id));
    }
    assert_eq!(seen_exts.len(), 20);
}

#[test]
fn macro_formats_have_expected_metadata_and_preset_membership() {
    let docm = spec_for_format(&rocx_io::FormatId::Docm).expect("docm spec");
    assert!(!docm.is_template);
    assert!(!docm.import_only);
    assert_eq!(docm.extensions, &["docm"]);

    let dotm = spec_for_format(&rocx_io::FormatId::Dotm).expect("dotm spec");
    assert!(dotm.is_template);
    assert!(!dotm.import_only);
    assert_eq!(dotm.extensions, &["dotm"]);

    let rec = AssociationSelection::from_preset(AssociationPreset::Recommended);
    assert!(!rec.contains(&rocx_io::FormatId::Docm));
    assert!(!rec.contains(&rocx_io::FormatId::Dotm));

    let office = AssociationSelection::from_preset(AssociationPreset::Office);
    assert!(office.contains(&rocx_io::FormatId::Docm));
    assert!(office.contains(&rocx_io::FormatId::Dotm));

    let all = AssociationSelection::from_preset(AssociationPreset::All);
    assert!(all.contains(&rocx_io::FormatId::Docm));
    assert!(all.contains(&rocx_io::FormatId::Dotm));

    let macro_csv = AssociationSelection::parse_cli_spec("docm, .dotm").expect("parse macro");
    assert_eq!(macro_csv.format_ids(), vec!["docm", "dotm"]);
    assert_eq!(macro_csv.extensions(), vec!["docm", "dotm"]);
}

#[test]
fn presets_and_cli_specs_parse_and_toggle_deterministically() {
    let none = AssociationSelection::from_preset(AssociationPreset::None);
    assert!(none.is_empty());
    assert_eq!(none.matching_preset(), Some(AssociationPreset::None));

    let rec = AssociationSelection::from_preset(AssociationPreset::Recommended);
    assert_eq!(rec.extensions(), vec!["docx", "dotx"]);
    assert_eq!(rec.matching_preset(), Some(AssociationPreset::Recommended));

    let office = AssociationSelection::from_preset(AssociationPreset::Office);
    assert_eq!(office.len(), 10);
    assert_eq!(office.matching_preset(), Some(AssociationPreset::Office));

    let all = AssociationSelection::from_preset(AssociationPreset::All);
    assert_eq!(all.len(), 15);
    assert_eq!(all.matching_preset(), Some(AssociationPreset::All));

    let custom = AssociationSelection::parse_cli_spec(".docx, md, wp6").expect("parse csv");
    assert_eq!(custom.len(), 3);
    assert_eq!(custom.matching_preset(), None);
    assert_eq!(custom.format_ids(), vec!["docx", "wpd", "markdown"]);

    assert!(AssociationSelection::parse_cli_spec("").is_err());
    assert!(AssociationSelection::parse_cli_spec("docx,unknownfmt").is_err());

    let mut mutable = rec.clone();
    mutable.set_enabled(rocx_io::FormatId::Pdf, true);
    assert!(mutable.contains(&rocx_io::FormatId::Pdf));
    mutable.set_enabled(rocx_io::FormatId::Pdf, false);
    assert_eq!(mutable, rec);

    for group in AssociationGroup::ALL {
        assert!(!group.display_name().is_empty());
        assert!(group.label_key().starts_with("dialogs.settings."));
    }
}

#[test]
fn community_identity_produces_expected_platform_names() {
    let id = InstallIdentity::community("0.1.0");
    assert_eq!(id.desktop_exe_name(true), "rocx.exe");
    assert_eq!(id.desktop_exe_name(false), "rocx");
    assert_eq!(id.cli_exe_name(true), "rocx-cli.exe");
    assert_eq!(id.worker_exe_name(false), "rocx-sandbox-worker");
    assert_eq!(id.installer_exe_name(true), "rocx-installer.exe");
    assert_eq!(id.linux_desktop_filename(), "dev.hefaistos68.rocx.desktop");
    assert_eq!(id.linux_mime_xml_filename(), "dev.hefaistos68.rocx.xml");
    assert_eq!(id.macos_bundle_dir_name(), "Rocx.app");
    assert_eq!(id.macos_icns_filename(), "Rocx.icns");
    let docx = spec_for_token("docx").unwrap();
    assert_eq!(id.windows_prog_id(docx), "Rocx.docx");
}
