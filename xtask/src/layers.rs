use std::collections::{HashMap, HashSet};
use std::fmt;

use cargo_metadata::{MetadataCommand, Package};

/// Architectural dependency layer for workspace crates (`L0` lowest -> `L7` highest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum Layer {
    L0 = 0,
    L1 = 1,
    L2 = 2,
    L3 = 3,
    L4 = 4,
    L5 = 5,
    L6 = 6,
    L7 = 7,
}

impl fmt::Display for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::L0 => f.write_str("L0"),
            Self::L1 => f.write_str("L1"),
            Self::L2 => f.write_str("L2"),
            Self::L3 => f.write_str("L3"),
            Self::L4 => f.write_str("L4"),
            Self::L5 => f.write_str("L5"),
            Self::L6 => f.write_str("L6"),
            Self::L7 => f.write_str("L7"),
        }
    }
}

/// Workspace crate and its internal workspace dependency names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageEdges {
    pub name: String,
    pub internal_deps: Vec<String>,
}

/// Violation reported by the workspace layer DAG enforcer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayerViolation {
    UndeclaredCrate(String),
    UpwardOrSameLayer {
        from: String,
        from_layer: Layer,
        to: String,
        to_layer: Layer,
    },
}

impl fmt::Display for LayerViolation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UndeclaredCrate(name) => {
                write!(
                    f,
                    "undeclared workspace crate `{name}` is missing from WORKSPACE_LAYERS"
                )
            }
            Self::UpwardOrSameLayer {
                from,
                from_layer,
                to,
                to_layer,
            } => write!(
                f,
                "forbidden layer edge `{from}` ({from_layer}) -> `{to}` ({to_layer})"
            ),
        }
    }
}

/// Pre-declared M0-M5 and Phase 2/3 workspace crate layer table.
pub const WORKSPACE_LAYERS: &[(&str, Layer)] = &[
    // L0
    ("rocx-contracts", Layer::L0),
    ("rocx-control-key", Layer::L0),
    ("rocx-os-sandbox", Layer::L0),
    // L1
    ("rocx-store", Layer::L1),
    ("rocx-fonts", Layer::L1),
    ("rocx-proof", Layer::L1),
    ("rocx-i18n", Layer::L1),
    // L2
    ("rocx-layout", Layer::L2),
    ("rocx-paint-ir", Layer::L2),
    // L3
    ("rocx-render", Layer::L3),
    ("rocx-io", Layer::L3),
    ("rocx-print", Layer::L3),
    ("rocx-recovery", Layer::L3),
    ("rocx-review", Layer::L3),
    ("rocx-sandbox", Layer::L3),
    ("rocx-versioning", Layer::L3),
    ("rocx-zotero", Layer::L3),
    // L4
    ("rocx-commands", Layer::L4),
    ("rocx-fidelity-core", Layer::L4),
    ("rocx-install", Layer::L4),
    // L5
    ("rocx-api", Layer::L5),
    ("rocx-pdf-fidelity", Layer::L5),
    // L6
    ("rocx-app-core", Layer::L6),
    // L7
    ("rocx", Layer::L7),
    ("m0-gpui-spike", Layer::L7),
    ("rocx-cli", Layer::L7),
    ("rocx-installer", Layer::L7),
    ("rocx-pdf-fidelity-cli", Layer::L7),
    ("rocx-sandbox-worker", Layer::L7),
    ("rocx-android-ffi", Layer::L7),
    ("xtask", Layer::L7),
];

/// Explicit same-layer dependency exemptions permitted by the architecture spec.
pub const ALLOWED_SAME_LAYER_EDGES: &[(&str, &str)] = &[
    ("rocx-print", "rocx-io"),
    ("rocx-paint-ir", "rocx-layout"),
    ("rocx-sandbox", "rocx-io"),
];

fn is_forbidden_edge(from: &str, from_layer: Layer, to: &str, to_layer: Layer) -> bool {
    if from_layer > to_layer {
        return false;
    }
    if from_layer == to_layer && ALLOWED_SAME_LAYER_EDGES.contains(&(from, to)) {
        return false;
    }
    true
}

/// Verifies that every workspace package is declared in `table` and only depends strictly downward
/// (or across an explicitly exempted same-layer edge).
pub fn verify_layers(
    packages: &[PackageEdges],
    table: &[(String, Layer)],
) -> Result<(), Vec<LayerViolation>> {
    let layer_map: HashMap<&str, Layer> = table
        .iter()
        .map(|(name, layer)| (name.as_str(), *layer))
        .collect();

    let mut violations = Vec::new();

    for pkg in packages {
        let Some(&from_layer) = layer_map.get(pkg.name.as_str()) else {
            violations.push(LayerViolation::UndeclaredCrate(pkg.name.clone()));
            continue;
        };

        for dep in &pkg.internal_deps {
            if let Some(&to_layer) = layer_map.get(dep.as_str())
                && is_forbidden_edge(&pkg.name, from_layer, dep, to_layer)
            {
                violations.push(LayerViolation::UpwardOrSameLayer {
                    from: pkg.name.clone(),
                    from_layer,
                    to: dep.clone(),
                    to_layer,
                });
            }
        }
    }

    if violations.is_empty() {
        Ok(())
    } else {
        Err(violations)
    }
}

fn collect_internal_deps(pkg: &Package, workspace_names: &HashSet<&str>) -> Vec<String> {
    let mut deps = Vec::new();
    for dep in &pkg.dependencies {
        if workspace_names.contains(dep.name.as_str()) && !deps.contains(&dep.name) {
            deps.push(dep.name.clone());
        }
    }
    deps
}

/// Loads `cargo metadata` for the current workspace and checks every member against `WORKSPACE_LAYERS`.
pub fn run_layers_check() -> Result<(), Vec<String>> {
    let metadata = MetadataCommand::new()
        .no_deps()
        .exec()
        .map_err(|err| vec![format!("failed to load cargo metadata: {err}")])?;

    let workspace_ids: HashSet<_> = metadata.workspace_members.iter().collect();
    let workspace_packages: Vec<&Package> = metadata
        .packages
        .iter()
        .filter(|pkg| workspace_ids.contains(&pkg.id))
        .collect();
    let workspace_names: HashSet<&str> = workspace_packages
        .iter()
        .map(|pkg| pkg.name.as_str())
        .collect();

    let packages: Vec<PackageEdges> = workspace_packages
        .iter()
        .map(|pkg| PackageEdges {
            name: pkg.name.to_string(),
            internal_deps: collect_internal_deps(pkg, &workspace_names),
        })
        .collect();

    let table: Vec<(String, Layer)> = WORKSPACE_LAYERS
        .iter()
        .map(|(name, layer)| ((*name).to_string(), *layer))
        .collect();

    verify_layers(&packages, &table)
        .map_err(|violations| violations.into_iter().map(|v| v.to_string()).collect())
}

#[cfg(test)]
mod tests;
