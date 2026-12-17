use gpui_kit::component::Side;
use gpui_kit::component::menu::PopupMenuItem;
use gpui_kit::{Bounds, point, px, size};
use rocx_i18n::Locale;

use super::{
    TOOLBAR_CUSTOMIZE_CHECK_SIDE, ToolbarLayouts, build_toolbar_customize_menu_items,
    build_toolbar_customize_popup_item, candidate_toolbar_slots, compute_drop_index,
    default_toolbar_slots, drop_indicator_x, is_known_toolbar_id,
    reconcile_loaded_qat_and_toolbar_layouts, reorder_toolbar_slot, resolve_toolbar_slots,
    sanitize_toolbar_layouts, sync_qat_into_toolbar_layouts, toggle_toolbar_slot,
};
use crate::feature_groups::FeatureVisibility;

#[test]
fn resolve_and_sanitize_toolbar_layouts_handles_defaults_extras_and_invalid_entries() {
    let empty = ToolbarLayouts::new();
    assert_eq!(
        resolve_toolbar_slots("standard", &empty),
        default_toolbar_slots("standard")
    );
    assert!(candidate_toolbar_slots("standard").contains(&"file.saveAs"));
    assert!(candidate_toolbar_slots("formatting").contains(&"text.superscript"));
    assert!(is_known_toolbar_id("picture"));
    assert!(!is_known_toolbar_id("unknown"));

    let mut raw = ToolbarLayouts::new();
    raw.insert(
        "formatting".to_owned(),
        vec![
            "text.italic".to_owned(),
            "text.bold".to_owned(),
            "text.bold".to_owned(),
            "bogus.slot".to_owned(),
            "text.superscript".to_owned(),
        ],
    );
    raw.insert("bogusToolbar".to_owned(), vec!["file.new".to_owned()]);
    let clean = sanitize_toolbar_layouts(&raw);
    assert!(!clean.contains_key("bogusToolbar"));
    assert_eq!(
        clean.get("formatting").unwrap(),
        &vec![
            "text.italic".to_owned(),
            "text.bold".to_owned(),
            "text.superscript".to_owned(),
        ]
    );
    assert_eq!(
        resolve_toolbar_slots("formatting", &clean),
        vec!["text.italic", "text.bold", "text.superscript"]
    );
}

#[test]
fn reorder_and_toggle_toolbar_slots_behave_deterministically() {
    let mut slots = vec![
        "a".to_owned(),
        "b".to_owned(),
        "c".to_owned(),
        "d".to_owned(),
    ];
    assert!(!reorder_toolbar_slot(&mut slots, 1, 1));
    assert!(!reorder_toolbar_slot(&mut slots, 1, 2));
    assert!(!reorder_toolbar_slot(&mut slots, 9, 0));
    assert!(!reorder_toolbar_slot(&mut slots, 0, 9));

    assert!(reorder_toolbar_slot(&mut slots, 0, 3));
    assert_eq!(slots, vec!["b", "c", "a", "d"]);

    assert!(reorder_toolbar_slot(&mut slots, 3, 0));
    assert_eq!(slots, vec!["d", "b", "c", "a"]);

    let candidates = candidate_toolbar_slots("formatting");
    let toggled_off = toggle_toolbar_slot(
        &["text.bold".to_owned(), "text.italic".to_owned()],
        &candidates,
        "text.bold",
    );
    assert_eq!(toggled_off, vec!["text.italic".to_owned()]);

    let toggled_on = toggle_toolbar_slot(&toggled_off, &candidates, "text.superscript");
    assert_eq!(
        toggled_on,
        vec!["text.italic".to_owned(), "text.superscript".to_owned()]
    );

    let unchanged = toggle_toolbar_slot(&toggled_on, &candidates, "not.a.slot");
    assert_eq!(unchanged, toggled_on);
}

#[test]
fn compute_drop_index_and_indicator_handle_ltr_and_rtl() {
    let bounds = vec![
        Bounds::new(point(px(10.0), px(0.0)), size(px(20.0), px(24.0))),
        Bounds::new(point(px(34.0), px(0.0)), size(px(20.0), px(24.0))),
        Bounds::new(point(px(58.0), px(0.0)), size(px(20.0), px(24.0))),
    ];
    assert_eq!(compute_drop_index(&[], px(20.0), false), 0);
    assert_eq!(compute_drop_index(&bounds, px(5.0), false), 0);
    assert_eq!(compute_drop_index(&bounds, px(25.0), false), 1);
    assert_eq!(compute_drop_index(&bounds, px(90.0), false), 3);
    assert_eq!(drop_indicator_x(&bounds, 0, false), Some(px(8.0)));
    assert_eq!(drop_indicator_x(&bounds, 3, false), Some(px(80.0)));

    let rtl_bounds = vec![
        Bounds::new(point(px(58.0), px(0.0)), size(px(20.0), px(24.0))),
        Bounds::new(point(px(34.0), px(0.0)), size(px(20.0), px(24.0))),
        Bounds::new(point(px(10.0), px(0.0)), size(px(20.0), px(24.0))),
    ];
    assert_eq!(compute_drop_index(&rtl_bounds, px(75.0), true), 0);
    assert_eq!(compute_drop_index(&rtl_bounds, px(48.0), true), 1);
    assert_eq!(compute_drop_index(&rtl_bounds, px(40.0), true), 2);
    assert_eq!(compute_drop_index(&rtl_bounds, px(5.0), true), 3);
    assert!(drop_indicator_x(&rtl_bounds, 0, true).is_some());
    assert!(drop_indicator_x(&rtl_bounds, 3, true).is_some());
}

#[test]
fn toolbar_customize_menu_places_checkmarks_on_right_and_preserves_icon_and_checked_state() {
    assert_eq!(TOOLBAR_CUSTOMIZE_CHECK_SIDE, Side::Right);

    let vis = FeatureVisibility::all_enabled();
    for (toolbar_id, enabled) in [
        (
            "standard",
            vec!["file.save".to_owned(), "edit.undo".to_owned()],
        ),
        ("qat", vec!["file.save".to_owned()]),
    ] {
        let items = build_toolbar_customize_menu_items(toolbar_id, &enabled, Locale::En, &vis);
        assert!(!items.is_empty());
        assert!(items.iter().any(|item| item.active));
        assert!(items.iter().any(|item| !item.active));

        for entry in &items {
            assert!(!entry.label.is_empty());
            let expected_active = enabled.iter().any(|s| s == entry.slot_id);
            assert_eq!(entry.active, expected_active);

            let popup_item = build_toolbar_customize_popup_item(entry, |_, _, _| {});
            assert!(matches!(
                popup_item,
                PopupMenuItem::Item {
                    icon: Some(_),
                    checked,
                    ref label,
                    ..
                } if checked == entry.active && label.as_ref() == entry.label
            ));
        }
    }
}

#[test]
fn build_toolbar_customize_menu_items_handles_empty_enabled_unknown_toolbar_and_feature_visibility()
{
    let vis = FeatureVisibility::all_enabled();
    let none_enabled = build_toolbar_customize_menu_items("formatting", &[], Locale::En, &vis);
    assert!(!none_enabled.is_empty());
    assert!(none_enabled.iter().all(|item| !item.active));

    assert!(build_toolbar_customize_menu_items("unknown", &[], Locale::En, &vis).is_empty());

    let minimal = FeatureVisibility::minimal();
    assert!(!build_toolbar_customize_menu_items("reviewing", &[], Locale::En, &vis).is_empty());
    assert!(build_toolbar_customize_menu_items("reviewing", &[], Locale::En, &minimal).is_empty());
    let std_minimal = build_toolbar_customize_menu_items("standard", &[], Locale::En, &minimal);
    assert!(std_minimal.iter().any(|item| item.slot_id == "file.save"));
}

#[test]
fn sync_and_reconcile_qat_and_toolbar_layouts_handle_defaults_custom_empty_and_stale() {
    let mut layouts = ToolbarLayouts::new();
    let default_vec: Vec<String> = rocx_commands::DEFAULT_QAT_SLOTS
        .iter()
        .map(|s| (*s).to_owned())
        .collect();

    // Syncing default slots removes any stale "qat" entry.
    layouts.insert("qat".to_owned(), vec!["file.save".to_owned()]);
    sync_qat_into_toolbar_layouts(&default_vec, &mut layouts);
    assert!(!layouts.contains_key("qat"));

    // Syncing custom slots writes sanitized order into layouts["qat"].
    sync_qat_into_toolbar_layouts(
        &[
            "text.bold".to_owned(),
            "bogus.slot".to_owned(),
            "file.save".to_owned(),
            "text.bold".to_owned(),
        ],
        &mut layouts,
    );
    assert_eq!(
        layouts.get("qat").unwrap(),
        &vec!["text.bold".to_owned(), "file.save".to_owned()]
    );

    // When qat_slots is still default (e.g. omitted from partial JSON), adopt layouts["qat"].
    let mut qat_from_layout = default_vec.clone();
    reconcile_loaded_qat_and_toolbar_layouts(&mut qat_from_layout, &mut layouts);
    assert_eq!(
        qat_from_layout,
        vec!["text.bold".to_owned(), "file.save".to_owned()]
    );
    assert_eq!(
        layouts.get("qat").unwrap(),
        &vec!["text.bold".to_owned(), "file.save".to_owned()]
    );

    // Explicit custom qat_slots wins over stale layouts["qat"].
    let mut custom_qat = vec!["edit.undo".to_owned(), "text.italic".to_owned()];
    reconcile_loaded_qat_and_toolbar_layouts(&mut custom_qat, &mut layouts);
    assert_eq!(
        custom_qat,
        vec!["edit.undo".to_owned(), "text.italic".to_owned()]
    );
    assert_eq!(layouts.get("qat").unwrap(), &custom_qat);

    // Explicit empty QAT [] stays empty and syncs to layouts["qat"] = [].
    let mut empty_qat = Vec::new();
    reconcile_loaded_qat_and_toolbar_layouts(&mut empty_qat, &mut layouts);
    assert!(empty_qat.is_empty());
    assert_eq!(layouts.get("qat").unwrap(), &Vec::<String>::new());
}
