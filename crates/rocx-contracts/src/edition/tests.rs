use super::EditionInfo;

#[test]
fn community_descriptor_defaults_and_banner_match_rocx_free() {
    let ed = EditionInfo::default();
    assert_eq!(ed, EditionInfo::COMMUNITY);
    assert!(ed.is_community());
    assert_eq!(ed.id, "community");
    assert_eq!(ed.display_name, "Rocx");
    assert_eq!(ed.binary_name, "rocx");
    assert_eq!(ed.cli_name, "rocx-cli");
    assert_eq!(ed.profile_dir_name, "Rocx");
    assert!(ed.capabilities.is_empty());
    assert!(!ed.has_capability("pro.core"));
    assert_eq!(ed.version_banner("0.1.0"), "rocx-cli 0.1.0");
}

#[test]
fn custom_edition_checks_capabilities_and_formats_tagged_banner() {
    const PRO_CAPS: &[&str] = &["pro.core", "pro.compliance"];
    let pro = EditionInfo {
        id: "pro",
        display_name: "Rocx Pro",
        binary_name: "rocx-pro",
        cli_name: "rocx-pro-cli",
        profile_dir_name: "Rocx",
        capabilities: PRO_CAPS,
    };

    assert!(!pro.is_community());
    assert!(pro.has_capability("pro.core"));
    assert!(pro.has_capability("pro.compliance"));
    assert!(!pro.has_capability("pro.unknown"));
    assert_eq!(pro.version_banner("1.2.3"), "rocx-pro-cli 1.2.3 (pro)");

    fn assert_serialize<T: serde::Serialize>(_: &T) {}
    assert_serialize(&pro);
}
