use super::*;

#[test]
fn style_inspector_formats_nested_runs_pending_props_empty_mark_and_paragraph_overrides() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, OoxmlPackage, WarningCollector, build_ooxml_part, ensure_part,
        read_xml_bounded,
    };

    let mut session = test_session_with_doc();
    let mut pkg = session.package().clone();
    let doc_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:pPr>
                    <w:jc w:val="both"/>
                    <w:spacing w:before="120" w:after="240" w:line="360" w:lineRule="auto"/>
                    <w:ind w:left="360" w:right="180" w:firstLine="240"/>
                  </w:pPr>
                  <w:sdt>
                    <w:sdtContent>
                      <w:r>
                        <w:rPr><w:rFonts w:ascii="Georgia"/><w:sz w:val="28"/><w:b/></w:rPr>
                        <w:t>NestedSdtText</w:t>
                      </w:r>
                    </w:sdtContent>
                  </w:sdt>
                </w:p>
                <w:p>
                  <w:pPr>
                    <w:ind w:hanging="360"/>
                    <w:rPr><w:rFonts w:ascii="Courier New"/><w:sz w:val="24"/><w:i/></w:rPr>
                  </w:pPr>
                </w:p>
              </w:body>
            </w:document>"#;
    let mut warnings = WarningCollector::new(16);
    let raw_doc = read_xml_bounded(doc_xml.as_bytes(), &ResourceLimits::default()).unwrap();
    let part = build_ooxml_part(
        pkg.main_part_id().clone(),
        CONTENT_TYPE_DOCUMENT_MAIN,
        &raw_doc,
        &mut warnings,
    )
    .unwrap();
    ensure_part(&mut pkg, part).unwrap();
    let bytes = pkg.to_bytes().unwrap();
    let (reloaded, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    session = EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap();

    let paras = session.store().body().index().paragraphs().to_vec();
    assert_eq!(paras.len(), 2);

    // Paragraph 0: nested SDT run + multi-attribute spacing & indents + human-readable labels/units.
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[0],
                utf16_offset: 3,
            },
        ))
        .unwrap();
    let sum_nested = build_style_inspector_summary(&session);
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("Alignment".to_owned(), "Justified".to_owned()))
    );
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("Space before".to_owned(), "6.0 pt".to_owned()))
    );
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("Space after".to_owned(), "12.0 pt".to_owned()))
    );
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("Line spacing".to_owned(), "1.50x".to_owned()))
    );
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("Left indent".to_owned(), "18.0 pt".to_owned()))
    );
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("Right indent".to_owned(), "9.0 pt".to_owned()))
    );
    assert!(
        sum_nested
            .direct_paragraph_overrides
            .contains(&("First line indent".to_owned(), "12.0 pt".to_owned()))
    );
    assert!(
        sum_nested
            .direct_run_overrides
            .contains(&("Font".to_owned(), "Georgia".to_owned()))
    );
    assert!(
        sum_nested
            .direct_run_overrides
            .contains(&("Font size".to_owned(), "14.0 pt".to_owned()))
    );
    assert!(
        sum_nested
            .direct_run_overrides
            .contains(&("Bold".to_owned(), "Yes".to_owned()))
    );
    assert!(
        sum_nested
            .effective_paragraph_summary
            .contains(&("Alignment".to_owned(), "Justified".to_owned()))
    );
    assert!(
        sum_nested
            .effective_run_summary
            .contains(&("Bold".to_owned(), "Yes".to_owned()))
    );
    assert!(
        sum_nested
            .effective_run_summary
            .contains(&("Italic".to_owned(), "No".to_owned()))
    );

    // Collapsed pending_run_props() updates direct & effective run summary immediately.
    execute_slot(&mut session, "font.size", Some(json!(22.0))).expect("pending size");
    let sum_pending = build_style_inspector_summary(&session);
    assert!(
        sum_pending
            .direct_run_overrides
            .contains(&("Font size".to_owned(), "22.0 pt".to_owned()))
    );
    assert!(
        sum_pending
            .effective_run_summary
            .contains(&("Font size".to_owned(), "22.0 pt".to_owned()))
    );

    // Paragraph 1: empty paragraph pPr/rPr + hanging indent.
    session
        .set_selection(rocx_commands::DocumentSelection::collapsed(
            rocx_store::StoryScope::Body,
            rocx_layout::CaretPosition {
                part_id: session.package().main_part_id().clone(),
                paragraph_id: paras[1],
                utf16_offset: 0,
            },
        ))
        .unwrap();
    let sum_empty = build_style_inspector_summary(&session);
    assert!(
        sum_empty
            .direct_paragraph_overrides
            .contains(&("Hanging indent".to_owned(), "18.0 pt".to_owned()))
    );
    assert!(
        sum_empty
            .direct_run_overrides
            .contains(&("Font".to_owned(), "Courier New".to_owned()))
    );
    assert!(
        sum_empty
            .direct_run_overrides
            .contains(&("Font size".to_owned(), "12.0 pt".to_owned()))
    );
    assert!(
        sum_empty
            .direct_run_overrides
            .contains(&("Italic".to_owned(), "Yes".to_owned()))
    );

    // `<w:outlineLvl w:val="255"/>` (`u8::MAX`) must not overflow in debug or wrap to "0".
    let mut ol_pkg = session.package().clone();
    let ol_xml = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
              <w:body>
                <w:p>
                  <w:pPr><w:outlineLvl w:val="255"/></w:pPr>
                  <w:r><w:t>BodyTextOutline255</w:t></w:r>
                </w:p>
              </w:body>
            </w:document>"#;
    let mut ol_warnings = WarningCollector::new(16);
    let ol_raw = read_xml_bounded(ol_xml.as_bytes(), &ResourceLimits::default()).unwrap();
    let ol_part = build_ooxml_part(
        ol_pkg.main_part_id().clone(),
        CONTENT_TYPE_DOCUMENT_MAIN,
        &ol_raw,
        &mut ol_warnings,
    )
    .unwrap();
    ensure_part(&mut ol_pkg, ol_part).unwrap();
    let ol_bytes = ol_pkg.to_bytes().unwrap();
    let (ol_reloaded, _) = OoxmlPackage::from_bytes(&ol_bytes, &ResourceLimits::DEFAULT).unwrap();
    let ol_session =
        EditorSession::from_package(ol_reloaded, None, SessionConfig::default()).unwrap();
    let sum_ol = build_style_inspector_summary(&ol_session);
    assert!(
        sum_ol
            .direct_paragraph_overrides
            .contains(&("Outline level".to_owned(), "256".to_owned()))
    );
}

#[test]
fn navigation_headings_format_word_char_stats_and_spotlight_swatches() {
    use rocx_contracts::NodeId;
    use rocx_i18n::{Locale, catalog};

    use super::super::{
        NavigationHeadingItem, NavigationTabKind, format_heading_stats, spotlight_rgb_hex,
    };

    assert_ne!(NavigationTabKind::Objects, NavigationTabKind::Headings);
    assert_ne!(NavigationTabKind::Objects, NavigationTabKind::Pages);
    assert_ne!(NavigationTabKind::Objects, NavigationTabKind::Find);

    let item = NavigationHeadingItem {
        title: "Chapter 1".to_owned(),
        level: 1,
        page_index: 0,
        page_number: "1".to_owned(),
        target_paragraph_id: NodeId(42),
        word_count: 15,
        char_count: 98,
    };
    let cat = catalog(Locale::En);
    let (badge, tip) = format_heading_stats(&item, cat);
    assert_eq!(badge, "15 w");
    assert_eq!(tip, "15 words, 98 chars");

    let hex_normal = spotlight_rgb_hex("Normal");
    let hex_h1 = spotlight_rgb_hex("Heading1");
    assert_eq!(hex_normal, spotlight_rgb_hex("Normal"));
    assert_ne!(hex_normal, hex_h1);
}

#[test]
fn format_recent_menu_entry_shows_parent_directory_without_filename() {
    let win_path = std::path::Path::new(r"C:\Users\andreas\Docs\report.docx");
    assert_eq!(
        super::super::format_recent_menu_entry(win_path),
        (
            "report.docx".to_owned(),
            r"C:\Users\andreas\Docs".to_owned()
        )
    );
    let matching = std::path::Path::new(r"C:\report\report.docx");
    assert_eq!(
        super::super::format_recent_menu_entry(matching),
        ("report.docx".to_owned(), r"C:\report".to_owned())
    );
    let bare = std::path::Path::new("report.docx");
    assert_eq!(
        super::super::format_recent_menu_entry(bare),
        ("report.docx".to_owned(), String::new())
    );
}

#[test]
fn thumbnail_columns_for_width_computes_responsive_breakpoints_and_handles_edge_inputs() {
    use super::super::{
        NAV_SCROLLBAR_GUTTER_PX, THUMBNAIL_COL_GAP_PX, THUMBNAIL_TILE_WIDTH_PX,
        THUMBNAIL_VIEWPORT_PAD_X_PX, thumbnail_columns_for_width, thumbnail_grid_width_px,
    };

    assert_eq!(thumbnail_columns_for_width(f32::NAN), 1);
    assert_eq!(thumbnail_columns_for_width(f32::INFINITY), 1);
    assert_eq!(thumbnail_columns_for_width(0.0), 1);
    assert_eq!(thumbnail_columns_for_width(-120.0), 1);

    // Min pane inner width (200 - 1 = 199) fits 1 column.
    assert_eq!(thumbnail_columns_for_width(199.0), 1);

    // Exact boundary for 2 columns: 2 * 116 + 8 + 2 * 6 + 16 = 268.0.
    assert_eq!(thumbnail_columns_for_width(267.5), 1);
    assert_eq!(thumbnail_columns_for_width(268.0), 2);
    // Default pane inner width (280 - 1 = 279) fits 2 columns including 16px scrollbar.
    assert_eq!(thumbnail_columns_for_width(279.0), 2);

    // Exact boundary for 3 columns: 3 * 116 + 16 + 12 + 16 = 392.0.
    assert_eq!(thumbnail_columns_for_width(391.5), 2);
    assert_eq!(thumbnail_columns_for_width(392.0), 3);

    // Exact boundary for 4 columns: 4 * 116 + 24 + 12 + 16 = 516.0; max docked pane (519) fits 4.
    assert_eq!(thumbnail_columns_for_width(515.5), 3);
    assert_eq!(thumbnail_columns_for_width(516.0), 4);
    assert_eq!(thumbnail_columns_for_width(519.0), 4);

    // Wider detached/custom widths continue scaling beyond 4 columns.
    let five_col_min = 5.0 * THUMBNAIL_TILE_WIDTH_PX
        + 4.0 * THUMBNAIL_COL_GAP_PX
        + 2.0 * THUMBNAIL_VIEWPORT_PAD_X_PX
        + NAV_SCROLLBAR_GUTTER_PX;
    assert_eq!(thumbnail_columns_for_width(five_col_min - 0.5), 4);
    assert_eq!(thumbnail_columns_for_width(five_col_min), 5);

    assert!((thumbnail_grid_width_px(0, 116.0, 8.0) - 116.0).abs() < 0.01);
    assert!((thumbnail_grid_width_px(1, 116.0, 8.0) - 116.0).abs() < 0.01);
    assert!((thumbnail_grid_width_px(2, 116.0, 8.0) - 240.0).abs() < 0.01);
    assert!((thumbnail_grid_width_px(4, 116.0, 8.0) - 488.0).abs() < 0.01);
}

#[test]
fn nav_scrollbar_viewport_sizing_matches_scrollbar_width_and_handles_edge_inputs() {
    use gpui_kit::component::scroll::Scrollbar;

    use super::super::{
        NAV_SCROLLBAR_GUTTER_PX, nav_scroll_content_padding_right_px, nav_scroll_content_width_px,
    };

    assert!((NAV_SCROLLBAR_GUTTER_PX - f32::from(Scrollbar::width())).abs() < 0.01);

    assert_eq!(nav_scroll_content_width_px(f32::NAN), 0.0);
    assert_eq!(nav_scroll_content_width_px(f32::INFINITY), 0.0);
    assert_eq!(nav_scroll_content_width_px(-10.0), 0.0);
    assert_eq!(nav_scroll_content_width_px(0.0), 0.0);
    assert_eq!(nav_scroll_content_width_px(12.0), 0.0);
    assert_eq!(nav_scroll_content_width_px(16.0), 0.0);
    assert!((nav_scroll_content_width_px(279.0) - 263.0).abs() < 0.01);

    assert!((nav_scroll_content_padding_right_px(f32::NAN) - 16.0).abs() < 0.01);
    assert!((nav_scroll_content_padding_right_px(-4.0) - 16.0).abs() < 0.01);
    assert!((nav_scroll_content_padding_right_px(0.0) - 16.0).abs() < 0.01);
    assert!((nav_scroll_content_padding_right_px(8.0) - 24.0).abs() < 0.01);
}

#[test]
fn virtual_thumbnail_grid_spacers_preserve_exact_total_row_height_across_columns() {
    use super::super::virtual_thumbnail_grid_spacers;

    let stride = 192.0_f32;
    for cols in 1..=4 {
        for total_pages in [1_usize, 7, 10, 200] {
            let total_rows = total_pages.div_ceil(cols);
            let expected_total_h = (total_rows as f32) * stride;

            let start_row = total_rows / 3;
            let end_row = ((start_row + 3).min(total_rows)).max(start_row + 1);
            let visible = (start_row * cols)..(end_row * cols).min(total_pages);
            let (top, bottom) = virtual_thumbnail_grid_spacers(total_pages, &visible, stride, cols);
            let rendered_h = ((end_row - start_row) as f32) * stride;
            assert!(
                (top + rendered_h + bottom - expected_total_h).abs() < 0.1,
                "cols={cols}, total_pages={total_pages}: top={top}, rendered={rendered_h}, bottom={bottom}, expected={expected_total_h}"
            );
        }
    }

    // Empty range at row 2 leaves top + bottom == total height.
    let (top_empty, bottom_empty) = virtual_thumbnail_grid_spacers(10, &(6..6), stride, 3);
    assert!((top_empty - 2.0 * stride).abs() < 0.01);
    assert!((bottom_empty - 2.0 * stride).abs() < 0.01);

    // Edge cases: zero pages, non-positive/NaN stride, and zero columns.
    assert_eq!(
        virtual_thumbnail_grid_spacers(0, &(0..0), stride, 3),
        (0.0, 0.0)
    );
    assert_eq!(
        virtual_thumbnail_grid_spacers(10, &(0..3), 0.0, 3),
        (0.0, 0.0)
    );
    assert_eq!(
        virtual_thumbnail_grid_spacers(10, &(0..3), f32::NAN, 3),
        (0.0, 0.0)
    );
    assert_eq!(
        virtual_thumbnail_grid_spacers(5, &(2..4), stride, 0),
        (2.0 * stride, stride)
    );
}

#[test]
fn ribbon_layout_specs_cover_every_non_backstage_group_and_slot_across_all_14_locales() {
    use std::collections::BTreeSet;

    use rocx_commands::{RIBBON_TABS, slot_descriptor};
    use rocx_i18n::{Locale, catalog};

    use super::super::{RibbonItemSpec, collect_spec_referenced_slots, ribbon_group_layout_spec};
    use crate::chrome_router::ribbon_group_dialog_launcher;

    fn collect_dropdown_label_keys(specs: &[RibbonItemSpec], keys: &mut Vec<&'static str>) {
        for spec in specs {
            match spec {
                RibbonItemSpec::Slot(_) => {}
                RibbonItemSpec::Dropdown { label_key, .. }
                | RibbonItemSpec::CompactDropdown { label_key, .. } => {
                    keys.push(*label_key);
                }
                RibbonItemSpec::TwoRows { top, bottom } => {
                    collect_dropdown_label_keys(top, keys);
                    collect_dropdown_label_keys(bottom, keys);
                }
            }
        }
    }

    let mut dropdown_label_keys = Vec::new();
    for tab in RIBBON_TABS {
        if tab.is_backstage {
            continue;
        }
        for grp in tab.groups {
            let specs = ribbon_group_layout_spec(grp.id)
                .unwrap_or_else(|| panic!("missing layout spec for group `{}`", grp.id));
            let mut covered = BTreeSet::new();
            collect_spec_referenced_slots(specs, &mut covered);

            for &sid in &covered {
                assert!(
                    slot_descriptor(sid).is_some(),
                    "layout spec for `{}` references unknown slot `{sid}`",
                    grp.id
                );
            }

            if let Some(launcher) = ribbon_group_dialog_launcher(grp.id) {
                covered.insert(launcher.slot_id);
            }

            for &slot_id in grp.slots {
                assert!(
                    covered.contains(slot_id),
                    "slot `{slot_id}` in group `{}` is neither in its layout spec nor its dialog launcher",
                    grp.id
                );
            }
            collect_dropdown_label_keys(specs, &mut dropdown_label_keys);
        }
    }

    assert!(!dropdown_label_keys.is_empty());
    for loc in Locale::ALL {
        let cat = catalog(loc);
        for &key in &dropdown_label_keys {
            let translated = cat.translate(key);
            assert!(
                !translated.trim().is_empty() && !translated.starts_with("??"),
                "missing translation for `{key}` in locale `{loc:?}`: `{translated}`"
            );
        }
    }
}

#[test]
fn grouped_dropdown_state_two_row_split_and_launcher_icon_handle_edge_cases() {
    use gpui_kit::assets::IconName;
    use rocx_commands::{SlotState, slot_descriptor};

    use super::super::{
        ProjectedSlot, RibbonMenuEntry, grouped_dropdown_state, ribbon_launcher_icon,
        split_slots_into_two_rows,
    };

    let make_slot = |id: &'static str, enabled: bool, active: bool| ProjectedSlot {
        descriptor: slot_descriptor(id).expect("valid slot"),
        label: id.to_owned(),
        tooltip: None,
        state: SlotState {
            enabled,
            active,
            reason_key: None,
            disabled_reason: String::new(),
        },
    };

    assert_eq!(grouped_dropdown_state(&[], &[]), (false, false));

    let entries = [
        RibbonMenuEntry::Slot("insert.pageBreak"),
        RibbonMenuEntry::Separator,
        RibbonMenuEntry::Slot("insert.sectionBreakNextPage"),
    ];
    let all_disabled = vec![
        make_slot("insert.pageBreak", false, false),
        make_slot("insert.sectionBreakNextPage", false, false),
    ];
    assert_eq!(
        grouped_dropdown_state(&entries, &all_disabled),
        (false, false)
    );

    let mixed = vec![
        make_slot("insert.pageBreak", false, false),
        make_slot("insert.sectionBreakNextPage", true, true),
    ];
    assert_eq!(grouped_dropdown_state(&entries, &mixed), (true, true));

    let missing = vec![make_slot("edit.copy", true, true)];
    assert_eq!(grouped_dropdown_state(&entries, &missing), (false, false));

    assert_eq!(split_slots_into_two_rows(0), (0, 0));
    assert_eq!(split_slots_into_two_rows(1), (1, 0));
    assert_eq!(split_slots_into_two_rows(2), (1, 1));
    assert_eq!(split_slots_into_two_rows(3), (2, 1));
    assert_eq!(split_slots_into_two_rows(4), (2, 2));
    assert_eq!(split_slots_into_two_rows(5), (3, 2));

    assert_eq!(
        ribbon_launcher_icon(false),
        IconName::SquareArrowOutDownRight
    );
    assert_eq!(ribbon_launcher_icon(true), IconName::SquareArrowOutDownLeft);
}

#[test]
fn selected_ribbon_tab_index_only_selects_file_when_backstage_is_open() {
    use crate::chrome_router::{HostChromeRouter, RibbonTabHeader};
    use crate::state::DesktopChromeState;

    let session = test_session_with_doc();
    let chrome = DesktopChromeState::from_settings(&DesktopSettings::default());
    let headers = HostChromeRouter::visible_ribbon_tab_headers_for_chrome(&session, &chrome);

    let file_ix = headers
        .iter()
        .position(|t| t.id == "file")
        .expect("file tab");
    let home_ix = headers
        .iter()
        .position(|t| t.id == "home")
        .expect("home tab");
    let view_ix = headers
        .iter()
        .position(|t| t.id == "view")
        .expect("view tab");
    assert_eq!(file_ix, 0);
    assert!(headers[file_ix].is_backstage);

    // Normal editing on Home: Home is selected, File is not.
    assert_eq!(
        super::super::selected_ribbon_tab_index(&headers, "home", false),
        Some(home_ix)
    );
    assert_eq!(
        super::super::active_strip_tab_id(&headers, "home"),
        Some("home")
    );

    // Clicking File opens Backstage: File becomes the selected tab while active strip tab stays intact.
    assert_eq!(
        super::super::selected_ribbon_tab_index(&headers, "view", true),
        Some(file_ix)
    );
    assert_eq!(
        super::super::active_strip_tab_id(&headers, "view"),
        Some("view")
    );

    // Closing Backstage restores selection to View.
    assert_eq!(
        super::super::selected_ribbon_tab_index(&headers, "view", false),
        Some(view_ix)
    );

    // Even if active_ribbon_tab is "file" while Backstage is closed, File must not be selected.
    assert_eq!(
        super::super::selected_ribbon_tab_index(&headers, "file", false),
        Some(home_ix)
    );
    assert_eq!(
        super::super::active_strip_tab_id(&headers, "file"),
        Some("home")
    );

    // Hidden/unknown contextual tab falls back to the first non-backstage tab ("home").
    assert_eq!(
        super::super::selected_ribbon_tab_index(&headers, "table", false),
        Some(home_ix)
    );
    assert_eq!(
        super::super::active_strip_tab_id(&headers, "table"),
        Some("home")
    );

    // Edge case: backstage-only headers.
    let backstage_only = [RibbonTabHeader {
        id: "file",
        label: "File".to_owned(),
        is_backstage: true,
    }];
    assert_eq!(
        super::super::selected_ribbon_tab_index(&backstage_only, "home", false),
        None
    );
    assert_eq!(
        super::super::selected_ribbon_tab_index(&backstage_only, "home", true),
        Some(0)
    );
    assert_eq!(
        super::super::active_strip_tab_id(&backstage_only, "home"),
        None
    );

    // Edge case: empty headers.
    assert_eq!(
        super::super::selected_ribbon_tab_index(&[], "home", false),
        None
    );
    assert_eq!(
        super::super::selected_ribbon_tab_index(&[], "home", true),
        None
    );
    assert_eq!(super::super::active_strip_tab_id(&[], "home"), None);
}
