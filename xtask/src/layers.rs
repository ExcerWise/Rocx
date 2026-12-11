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
    // L4
    ("rocx-commands", Layer::L4),
    ("rocx-install", Layer::L4),
    // L5
    ("rocx-api", Layer::L5),
    // L6
    ("rocx-app-core", Layer::L6),
    // L7
    ("rocx", Layer::L7),
    ("m0-gpui-spike", Layer::L7),
    ("rocx-cli", Layer::L7),
    ("rocx-installer", Layer::L7),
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
mod tests {
    use super::*;

    #[test]
    fn verify_layers_accepts_strictly_downward_edges() {
        let table = vec![
            ("rocx-contracts".into(), Layer::L0),
            ("rocx-paint-ir".into(), Layer::L2),
            ("rocx-render".into(), Layer::L3),
        ];
        let pkgs = vec![
            PackageEdges {
                name: "rocx-contracts".into(),
                internal_deps: vec![],
            },
            PackageEdges {
                name: "rocx-paint-ir".into(),
                internal_deps: vec!["rocx-contracts".into()],
            },
            PackageEdges {
                name: "rocx-render".into(),
                internal_deps: vec!["rocx-contracts".into(), "rocx-paint-ir".into()],
            },
        ];
        assert!(verify_layers(&pkgs, &table).is_ok());
    }

    #[test]
    fn verify_layers_rejects_upward_and_undeclared_crates() {
        let table = vec![
            ("rocx-contracts".into(), Layer::L0),
            ("rocx-render".into(), Layer::L3),
        ];
        let pkgs = vec![
            PackageEdges {
                name: "rocx-contracts".into(),
                internal_deps: vec!["rocx-render".into()],
            },
            PackageEdges {
                name: "mystery-crate".into(),
                internal_deps: vec![],
            },
        ];
        let violations =
            verify_layers(&pkgs, &table).expect_err("must reject upward and undeclared crates");
        assert!(violations.iter().any(|v| matches!(
            v,
            LayerViolation::UpwardOrSameLayer { from, to, .. }
                if from == "rocx-contracts" && to == "rocx-render"
        )));
        assert!(violations.iter().any(|v| matches!(
            v,
            LayerViolation::UndeclaredCrate(name) if name == "mystery-crate"
        )));
    }

    #[test]
    fn verify_layers_handles_same_layer_exemptions_and_rejections() {
        let table: Vec<(String, Layer)> = WORKSPACE_LAYERS
            .iter()
            .map(|(name, layer)| ((*name).to_string(), *layer))
            .collect();

        let allowed = vec![
            PackageEdges {
                name: "rocx-layout".into(),
                internal_deps: vec![],
            },
            PackageEdges {
                name: "rocx-paint-ir".into(),
                internal_deps: vec!["rocx-layout".into()],
            },
            PackageEdges {
                name: "rocx-io".into(),
                internal_deps: vec![],
            },
            PackageEdges {
                name: "rocx-print".into(),
                internal_deps: vec!["rocx-io".into()],
            },
        ];
        assert!(verify_layers(&allowed, &table).is_ok());

        let forbidden_same = vec![
            PackageEdges {
                name: "rocx-io".into(),
                internal_deps: vec![],
            },
            PackageEdges {
                name: "rocx-render".into(),
                internal_deps: vec!["rocx-io".into()],
            },
        ];
        let violations = verify_layers(&forbidden_same, &table)
            .expect_err("must reject unexempted same-layer edge");
        assert_eq!(
            violations,
            vec![LayerViolation::UpwardOrSameLayer {
                from: "rocx-render".into(),
                from_layer: Layer::L3,
                to: "rocx-io".into(),
                to_layer: Layer::L3,
            }]
        );
    }

    #[test]
    fn workspace_layers_table_has_unique_entries() {
        let mut seen = HashSet::new();
        for (name, _) in WORKSPACE_LAYERS {
            assert!(
                seen.insert(*name),
                "duplicate entry in WORKSPACE_LAYERS: {name}"
            );
        }
    }

    #[test]
    fn verify_layers_enforces_l0_through_l7_hierarchy() {
        let table: Vec<(String, Layer)> = WORKSPACE_LAYERS
            .iter()
            .map(|(name, layer)| ((*name).to_string(), *layer))
            .collect();
        let layer_of = |target: &str| -> Layer {
            table
                .iter()
                .find(|(name, _)| name == target)
                .map(|(_, layer)| *layer)
                .expect("crate present in WORKSPACE_LAYERS")
        };

        assert_eq!(layer_of("rocx-commands"), Layer::L4);
        assert_eq!(layer_of("rocx-api"), Layer::L5);
        assert_eq!(layer_of("rocx-app-core"), Layer::L6);
        assert_eq!(layer_of("rocx"), Layer::L7);
        assert_eq!(layer_of("rocx-cli"), Layer::L7);
        assert_eq!(layer_of("m0-gpui-spike"), Layer::L7);
        assert_eq!(layer_of("xtask"), Layer::L7);
        assert_eq!(Layer::L6.to_string(), "L6");
        assert_eq!(Layer::L7.to_string(), "L7");

        let valid = vec![
            PackageEdges {
                name: "rocx-commands".into(),
                internal_deps: vec!["rocx-contracts".into()],
            },
            PackageEdges {
                name: "rocx-api".into(),
                internal_deps: vec!["rocx-commands".into()],
            },
            PackageEdges {
                name: "rocx-cli".into(),
                internal_deps: vec!["rocx-api".into()],
            },
        ];
        assert!(verify_layers(&valid, &table).is_ok());

        for (from, to, expected_from_layer, expected_to_layer) in [
            ("rocx-commands", "rocx-api", Layer::L4, Layer::L5),
            ("rocx-api", "rocx-app-core", Layer::L5, Layer::L6),
            ("rocx-api", "rocx-cli", Layer::L5, Layer::L7),
            ("rocx", "xtask", Layer::L7, Layer::L7),
            ("rocx-api", "rocx-api", Layer::L5, Layer::L5),
        ] {
            let pkgs = vec![PackageEdges {
                name: from.into(),
                internal_deps: vec![to.into()],
            }];
            let err = verify_layers(&pkgs, &table).expect_err("must reject upward/same-layer edge");
            assert_eq!(
                err,
                vec![LayerViolation::UpwardOrSameLayer {
                    from: from.into(),
                    from_layer: expected_from_layer,
                    to: to.into(),
                    to_layer: expected_to_layer,
                }]
            );
        }
    }

    #[test]
    fn live_workspace_passes_run_layers_check_and_display_formatting() {
        run_layers_check().expect("live workspace architecture layers");
        assert_eq!(Layer::L0.to_string(), "L0");
        assert_eq!(Layer::L3.to_string(), "L3");
        let undeclared = LayerViolation::UndeclaredCrate("extra-crate".to_owned());
        assert!(undeclared.to_string().contains("extra-crate"));
        let upward = LayerViolation::UpwardOrSameLayer {
            from: "a".to_owned(),
            from_layer: Layer::L0,
            to: "b".to_owned(),
            to_layer: Layer::L2,
        };
        assert!(upward.to_string().contains("L0") && upward.to_string().contains("L2"));
    }
}
