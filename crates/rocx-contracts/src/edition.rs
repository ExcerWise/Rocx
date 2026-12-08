//! Edition identity and capability descriptor primitives for open-core distributions.

use serde::Serialize;

/// Immutable metadata describing a compiled `Rocx` edition (e.g., Community vs. Pro).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct EditionInfo {
    /// Machine-readable edition identifier (`"community"`, `"pro"`, etc.).
    pub id: &'static str,
    /// Human-readable application display name used in window titles and help banners.
    pub display_name: &'static str,
    /// Primary desktop executable name (`"rocx"`, `"rocx-pro"`, etc.).
    pub binary_name: &'static str,
    /// CLI executable name (`"rocx-cli"`, `"rocx-pro-cli"`, etc.).
    pub cli_name: &'static str,
    /// Per-user profile directory name under the OS app-data root.
    pub profile_dir_name: &'static str,
    /// Static capability identifiers enabled by this edition build.
    pub capabilities: &'static [&'static str],
}

impl EditionInfo {
    /// Standard MIT-licensed `Rocx` Community edition descriptor.
    pub const COMMUNITY: Self = Self {
        id: "community",
        display_name: "Rocx",
        binary_name: "rocx",
        cli_name: "rocx-cli",
        profile_dir_name: "Rocx",
        capabilities: &[],
    };

    /// Returns `true` when `capability` is listed in [`Self::capabilities`].
    #[must_use]
    pub fn has_capability(&self, capability: &str) -> bool {
        self.capabilities.contains(&capability)
    }

    /// Returns `true` when this descriptor identifies the Community edition.
    #[must_use]
    pub fn is_community(&self) -> bool {
        self.id == Self::COMMUNITY.id
    }

    /// Formats the CLI `--version` banner string for `version`.
    #[must_use]
    pub fn version_banner(&self, version: &str) -> String {
        if self.is_community() {
            format!("{} {version}", self.cli_name)
        } else {
            format!("{} {version} ({})", self.cli_name, self.id)
        }
    }
}

impl Default for EditionInfo {
    fn default() -> Self {
        Self::COMMUNITY
    }
}

#[cfg(test)]
mod tests {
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
}
