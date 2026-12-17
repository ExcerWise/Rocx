use std::collections::BTreeSet;

use crate::ShapePresetKind;

use super::{ShapeTemplateCategory, parse_svg_to_bez_path, shape_template_catalog};

#[test]
fn shape_template_catalog_covers_all_categories_and_presets_with_valid_svgs() {
    let catalog = shape_template_catalog();
    assert!(!catalog.entries().is_empty());

    let mut seen_ids = BTreeSet::new();
    let mut covered_prsts = BTreeSet::new();
    for cat in ShapeTemplateCategory::ALL {
        let count = catalog.by_category(cat).count();
        assert!(count > 0, "category {cat:?} must contain templates");
    }
    for entry in catalog.entries() {
        assert!(
            seen_ids.insert(entry.id.as_str()),
            "duplicate template id `{}`",
            entry.id
        );
        assert!(
            !entry.label_key.is_empty(),
            "template `{}` missing label_key",
            entry.id
        );
        let kind = entry
            .preset_kind()
            .unwrap_or_else(|| panic!("template `{}` has unknown prst `{}`", entry.id, entry.prst));
        covered_prsts.insert(kind);
        let path = entry
            .to_bez_path(40.0, 24.0)
            .unwrap_or_else(|| panic!("template `{}` SVG failed to parse", entry.id));
        assert!(!path.elements().is_empty());
    }
    for kind in ShapePresetKind::ALL {
        assert!(
            covered_prsts.contains(&kind),
            "ShapePresetKind::{kind:?} has no JSON template entry"
        );
    }
}

#[test]
fn svg_path_parser_handles_relative_bezier_and_invalid_inputs() {
    let rel = "<svg viewBox=\"0 0 10 10\"><path d=\"m 1 2 l 3 0 h 2 v -1 q 1 1 2 2 c 0 1 -1 2 -2 2 z\"/></svg>";
    let bez = parse_svg_to_bez_path(rel, 100.0, 50.0).expect("parse relative svg");
    assert!(bez.elements().len() >= 6);

    assert!(parse_svg_to_bez_path("<svg/>", 40.0, 40.0).is_none());
    assert!(parse_svg_to_bez_path(rel, 0.0, 40.0).is_none());
    assert!(parse_svg_to_bez_path(rel, f64::NAN, 40.0).is_none());
}
