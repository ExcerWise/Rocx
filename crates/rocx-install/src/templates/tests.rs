use std::collections::BTreeMap;
use std::path::Path;

use crate::catalog::{
    ASSOCIATION_CATALOG, AssociationPreset, AssociationSelection, InstallIdentity,
};

use super::{
    render_linux_desktop_entry, render_linux_shared_mime_xml, render_macos_info_plist,
    update_mimeapps_list, update_path_env_string,
};

#[test]
fn info_plist_contains_all_catalog_extensions_and_alternate_rank() {
    let id = InstallIdentity::community("0.1.0");
    let plist = render_macos_info_plist(&id);
    assert!(plist.contains("<string>dev.hefaistos68.rocx</string>"));
    assert!(plist.contains("<string>Rocx.icns</string>"));
    assert!(plist.contains("<string>Alternate</string>"));
    assert!(plist.contains("<key>UTImportedTypeDeclarations</key>"));
    for spec in ASSOCIATION_CATALOG {
        assert!(
            plist.contains(spec.display_name),
            "missing type {}",
            spec.display_name
        );
        for ext in spec.extensions {
            assert!(
                plist.contains(&format!("<string>{ext}</string>")),
                "missing extension {ext}"
            );
        }
    }
}

#[test]
fn linux_desktop_and_mime_xml_match_selection() {
    let id = InstallIdentity::community("0.1.0");
    let sel = AssociationSelection::from_preset(AssociationPreset::Recommended);
    let desktop = render_linux_desktop_entry(
        &id,
        Path::new("/opt/Rocx App/bin/rocx"),
        "dev.hefaistos68.rocx",
        &sel,
    );
    assert!(desktop.contains("Exec=\"/opt/Rocx App/bin/rocx\" -- %U"));
    assert!(desktop.contains("MimeType=application/vnd.openxmlformats-officedocument.wordprocessingml.document;application/vnd.openxmlformats-officedocument.wordprocessingml.template;"));

    let empty_desktop = render_linux_desktop_entry(
        &id,
        Path::new("/usr/bin/rocx"),
        "dev.hefaistos68.rocx",
        &AssociationSelection::empty(),
    );
    assert!(!empty_desktop.contains("MimeType="));

    let mime_xml = render_linux_shared_mime_xml(&id);
    assert!(mime_xml.contains("*.dotx"));
    assert!(mime_xml.contains("*.fodt"));
    assert!(mime_xml.contains("*.wp6"));
    assert!(mime_xml.contains("*.markdown"));
}

#[test]
fn mimeapps_list_preserves_unrelated_entries_and_restores_prior_defaults() {
    let initial = "\
[Added Associations]
text/plain=org.gnome.TextEditor.desktop;

[Default Applications]
application/pdf=org.gnome.Evince.desktop
text/plain=org.gnome.TextEditor.desktop
";
    let (updated, prev) = update_mimeapps_list(
        initial,
        "dev.hefaistos68.rocx.desktop",
        &[
            "application/pdf",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ],
        &BTreeMap::new(),
    );
    assert!(updated.contains("[Added Associations]\ntext/plain=org.gnome.TextEditor.desktop;"));
    assert!(updated.contains("application/pdf=dev.hefaistos68.rocx.desktop"));
    assert!(updated.contains("text/plain=org.gnome.TextEditor.desktop"));
    assert_eq!(
        prev.get("application/pdf"),
        Some(&Some("org.gnome.Evince.desktop".to_owned()))
    );
    assert_eq!(
        prev.get("application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
        Some(&None)
    );

    let (restored, prev_after) =
        update_mimeapps_list(&updated, "dev.hefaistos68.rocx.desktop", &[], &prev);
    assert!(restored.contains("application/pdf=org.gnome.Evince.desktop"));
    assert!(!restored.contains("dev.hefaistos68.rocx.desktop"));
    assert!(prev_after.is_empty());
}

#[test]
fn path_env_string_adds_dedups_and_removes_cleanly() {
    let added = update_path_env_string(
        r"C:\Windows\System32;C:\Tools\",
        r"C:\Users\me\AppData\Local\Programs\Rocx",
        ';',
        true,
        true,
    );
    assert_eq!(
        added,
        r"C:\Windows\System32;C:\Tools\;C:\Users\me\AppData\Local\Programs\Rocx"
    );
    let deduped = update_path_env_string(
        &added,
        r"c:\users\me\appdata\local\programs\rocx\",
        ';',
        true,
        true,
    );
    assert_eq!(deduped, added);
    let removed = update_path_env_string(
        &added,
        r"C:\Users\me\AppData\Local\Programs\Rocx",
        ';',
        false,
        true,
    );
    assert_eq!(removed, r"C:\Windows\System32;C:\Tools\");
}
