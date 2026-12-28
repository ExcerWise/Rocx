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
    let violations =
        verify_layers(&forbidden_same, &table).expect_err("must reject unexempted same-layer edge");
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
    assert_eq!(layer_of("rocx-fidelity-core"), Layer::L4);
    assert_eq!(layer_of("rocx-api"), Layer::L5);
    assert_eq!(layer_of("rocx-pdf-fidelity"), Layer::L5);
    assert_eq!(layer_of("rocx-app-core"), Layer::L6);
    assert_eq!(layer_of("rocx"), Layer::L7);
    assert_eq!(layer_of("rocx-cli"), Layer::L7);
    assert_eq!(layer_of("rocx-pdf-fidelity-cli"), Layer::L7);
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
            name: "rocx-fidelity-core".into(),
            internal_deps: vec!["rocx-contracts".into()],
        },
        PackageEdges {
            name: "rocx-pdf-fidelity".into(),
            internal_deps: vec!["rocx-fidelity-core".into()],
        },
        PackageEdges {
            name: "rocx-pdf-fidelity-cli".into(),
            internal_deps: vec!["rocx-pdf-fidelity".into()],
        },
        PackageEdges {
            name: "xtask".into(),
            internal_deps: vec!["rocx-fidelity-core".into()],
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
