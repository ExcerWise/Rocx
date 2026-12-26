use std::sync::Arc;

use rocx_commands::{EditorSession, RIBBON_TABS, SessionConfig, SlotShape};
use rocx_contracts::{NodeId, ResourceLimits};
use rocx_i18n::{Locale, catalog};
use rocx_store::{
    NodeKind, OoxmlAttribute, OoxmlElement, PrefixTag, XmlNamespace, embedded_default_normal_dotx,
    ensure_settings_part, new_document_from_template, upsert_settings_element,
};

use crate::chrome_router::HostChromeRouter;
use crate::profile::DesktopSettings;
use crate::state::DesktopChromeState;

use super::{
    clear_reviewer_filter_payload, collect_font_family_catalog, collect_style_quick_picks,
    image_wrap_presets, locale_display_name, margin_presets, markup_mode_presets,
    orientation_presets, page_size_presets, paragraph_border_presets,
    should_attach_slot_dropdown_menu, slot_icon, table_align_presets, table_border_presets,
    toggle_markup_category_payload, toggle_reviewer_filter_payload,
};

#[test]
fn font_family_catalog_deduplicates_case_insensitively_and_pins_word_fonts() {
    let sys = vec![
        "calibri".to_owned(),
        "Zebra Sans".to_owned(),
        "Arial".to_owned(),
        "Alpha Mono".to_owned(),
    ];
    let doc = vec!["Alpha Mono".to_owned(), "Document Custom".to_owned()];
    let list = collect_font_family_catalog(&sys, &doc);
    assert_eq!(list[0], "Calibri");
    assert!(
        list.iter()
            .filter(|f| f.eq_ignore_ascii_case("calibri"))
            .count()
            == 1
    );
    assert!(
        list.iter()
            .filter(|f| f.eq_ignore_ascii_case("alpha mono"))
            .count()
            == 1
    );
    assert!(list.iter().any(|f| f == "Document Custom"));
    assert!(list.iter().any(|f| f == "Zebra Sans"));
}

#[test]
fn style_quick_picks_resolve_valid_cascade_previews() {
    let tpl = embedded_default_normal_dotx();
    let pkg = new_document_from_template(&tpl, None, false).expect("doc");
    let session = EditorSession::from_package(pkg, None, SessionConfig::default()).expect("sess");
    let picks = collect_style_quick_picks(&session);
    assert!(!picks.is_empty());
    assert!(picks.iter().any(|p| p.style_id == "Normal"));
}

#[test]
fn presets_and_slot_icons_cover_every_ribbon_slot_with_valid_i18n() {
    for loc in Locale::ALL {
        let cat = catalog(loc);
        let margins = margin_presets(cat);
        let orientations = orientation_presets(cat);
        let page_sizes = page_size_presets(cat);
        let wraps = image_wrap_presets(cat);
        let aligns = table_align_presets(cat);
        let para_borders = paragraph_border_presets(cat);
        let tbl_borders = table_border_presets(cat);

        assert_eq!(margins.len(), 4);
        assert_eq!(orientations.len(), 2);
        assert_eq!(page_sizes.len(), 5);
        assert_eq!(wraps.len(), 7);
        assert_eq!(aligns.len(), 3);
        assert_eq!(para_borders.len(), 4);
        assert_eq!(tbl_borders.len(), 2);

        for (_, label) in &margins {
            assert!(!label.is_empty() && !label.starts_with("??"), "{label}");
        }
        for (label, _) in para_borders.iter().chain(tbl_borders.iter()) {
            assert!(!label.is_empty() && !label.starts_with("??"), "{label}");
        }
        assert!(!locale_display_name(loc).is_empty());
    }
    assert_eq!(locale_display_name(Locale::Ko), "한국어");
    for tab in RIBBON_TABS {
        for group in tab.groups {
            for slot_id in group.slots {
                let _ = slot_icon(slot_id);
            }
        }
    }
    for review_slot in [
        "review.track_changes",
        "review.markup_mode",
        "review.show_markup",
        "review.reviewing_pane",
        "review.accept",
        "review.accept_next",
        "review.accept_all",
        "review.reject",
        "review.reject_next",
        "review.reject_all",
        "review.prev_change",
        "review.next_change",
        "comment.new",
        "comment.delete",
        "comment.prev",
        "comment.next",
        "comment.show_pane",
        "compare.documents",
        "review.merge",
        "review.inspectPrivacy",
        "review.redact",
        "file.exportFodt",
        "file.exportHwpx",
        "file.exportRtf",
        "file.exportTxt",
        "file.exportHtml",
        "file.exportEpub",
        "version.history",
        "version.save_named",
        "review.protectDocument",
        "view.printLayout",
        "view.webLayout",
        "view.draftView",
        "view.outlineView",
        "view.readMode",
        "view.fullScreen",
        "view.printPreview",
        "view.singlePage",
        "view.multiPage",
        "view.bookView",
        "view.hideWhitespace",
        "view.splitView",
        "view.splitSideBySide",
        "table.sort",
        "table.convertTextToTable",
        "table.convertTableToText",
    ] {
        assert_ne!(
            slot_icon(review_slot),
            gpui_kit::assets::IconName::SlidersHorizontal,
            "review slot `{review_slot}` must map to an explicit IconName"
        );
    }
    for loc in Locale::ALL {
        let modes = markup_mode_presets(catalog(loc));
        assert_eq!(modes.len(), 4);
        for (_, _, label) in modes {
            assert!(!label.is_empty() && !label.starts_with("??"), "{label}");
        }
    }
}

#[test]
fn page_layout_presets_and_swatches_resolve_all_14_locales() {
    for loc in Locale::ALL {
        let cat = catalog(loc);
        let cols = super::column_presets(cat);
        assert_eq!(cols.len(), 3);
        for (_, label) in cols {
            assert!(!label.is_empty() && !label.starts_with("??"), "{label}");
        }
        let ln = super::line_numbers_presets(cat);
        assert_eq!(ln.len(), 4);
        for (_, label) in ln {
            assert!(!label.is_empty() && !label.starts_with("??"), "{label}");
        }
        assert!(super::page_color_swatches().len() >= 8);
        for swatch in super::page_color_swatches() {
            let label = cat.translate(swatch.label_key);
            assert!(!label.is_empty() && !label.starts_with("??"), "{label}");
        }
    }
}

#[test]
fn disabled_dropdown_and_color_split_slots_suppress_popup_menus() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    let chrome = DesktopChromeState::from_settings(&DesktopSettings::default());

    // Editable document: wired Dropdown/ColorSplit slots allow menus.
    let editable_tabs = HostChromeRouter::project_ribbon_tabs(&session, &chrome);
    let mut saw_design_theme_dropdown = false;
    let mut saw_enabled_dropdown = false;
    let mut saw_enabled_color_split = false;
    for tab in &editable_tabs {
        for grp in &tab.groups {
            for slot in &grp.slots {
                if matches!(
                    slot.descriptor.shape,
                    SlotShape::Dropdown | SlotShape::ColorSplit
                ) {
                    assert_eq!(should_attach_slot_dropdown_menu(slot), slot.state.enabled);
                    if slot.descriptor.id == "design.themes" {
                        assert!(should_attach_slot_dropdown_menu(slot));
                        saw_design_theme_dropdown = true;
                    } else if slot.descriptor.shape == SlotShape::Dropdown && slot.state.enabled {
                        saw_enabled_dropdown = true;
                    } else if slot.descriptor.shape == SlotShape::ColorSplit && slot.state.enabled {
                        saw_enabled_color_split = true;
                    }
                }
            }
        }
    }
    assert!(saw_design_theme_dropdown);
    assert!(saw_enabled_dropdown);
    assert!(saw_enabled_color_split);

    // Read-only protected document: every formatting Dropdown and ColorSplit suppresses its popup menu.
    let mut pkg = session.package().clone();
    ensure_settings_part(&mut pkg).expect("settings");
    let prot = OoxmlElement {
        id: NodeId(0),
        kind: NodeKind::Generic,
        prefix_tag: PrefixTag::W,
        namespace: XmlNamespace::Wml,
        local_name: Arc::from("documentProtection"),
        meta: None,
        attributes: Box::new([
            OoxmlAttribute::new(
                XmlNamespace::Wml,
                Arc::from("edit"),
                Some(Arc::from("w")),
                "readOnly",
            ),
            OoxmlAttribute::new(
                XmlNamespace::Wml,
                Arc::from("enforcement"),
                Some(Arc::from("w")),
                "1",
            ),
        ]),
        children: Box::new([]),
    };
    upsert_settings_element(&mut pkg, "documentProtection", Some(prot)).expect("protect");
    let bytes = pkg.to_bytes().expect("bytes");
    let (reloaded, _) =
        rocx_store::OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reload");
    session = EditorSession::from_package(reloaded, None, SessionConfig::default()).unwrap();

    let ro_tabs = HostChromeRouter::project_ribbon_tabs(&session, &chrome);
    for slot_id in [
        "font.family",
        "font.size",
        "styles.gallery",
        "design.themes",
        "design.colors",
        "design.fonts",
        "text.color",
        "text.highlight",
        "paragraph.shading",
    ] {
        let slot = ro_tabs
            .iter()
            .flat_map(|t| &t.groups)
            .flat_map(|g| &g.slots)
            .find(|s| s.descriptor.id == slot_id)
            .unwrap_or_else(|| panic!("missing slot `{slot_id}`"));
        assert!(!slot.state.enabled, "{slot_id} should be disabled");
        assert!(
            !should_attach_slot_dropdown_menu(slot),
            "{slot_id} must not attach popup menu when disabled"
        );
    }
}

#[test]
fn review_markup_mode_and_reviewer_filter_payloads_round_trip() {
    use rocx_commands::execute_slot;
    use rocx_contracts::{MarkupFilter, MarkupViewMode};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    for loc in Locale::ALL {
        let modes = markup_mode_presets(catalog(loc));
        assert_eq!(modes.len(), 4);
        assert_eq!(modes[0].1, MarkupViewMode::AllMarkup);
        assert_eq!(modes[1].1, MarkupViewMode::SimpleMarkup);
        assert_eq!(modes[2].1, MarkupViewMode::NoMarkup);
        assert_eq!(modes[3].1, MarkupViewMode::Original);
        for (wire, mode, label) in &modes {
            assert!(!label.trim().is_empty() && !label.starts_with("??"));
            execute_slot(
                &mut session,
                "review.markup_mode",
                Some(serde_json::Value::String((*wire).to_owned())),
            )
            .expect("set markup mode");
            assert_eq!(session.markup_mode(), *mode);
        }
    }

    for (field, check_fn) in [
        (
            "showComments",
            (|f: &MarkupFilter| f.show_comments) as fn(&MarkupFilter) -> bool,
        ),
        (
            "showInsertionsDeletions",
            (|f: &MarkupFilter| f.show_insertions_deletions) as fn(&MarkupFilter) -> bool,
        ),
        (
            "showFormatting",
            (|f: &MarkupFilter| f.show_formatting) as fn(&MarkupFilter) -> bool,
        ),
    ] {
        let payload = toggle_markup_category_payload(session.markup_filter(), field);
        execute_slot(&mut session, "review.show_markup", Some(payload))
            .expect("toggle category off");
        assert!(!check_fn(session.markup_filter()));
        let restore = toggle_markup_category_payload(session.markup_filter(), field);
        execute_slot(&mut session, "review.show_markup", Some(restore))
            .expect("toggle category on");
        assert!(check_fn(session.markup_filter()));
    }

    let hide_alice = toggle_reviewer_filter_payload(session.markup_filter(), "Alice");
    execute_slot(&mut session, "review.show_markup", Some(hide_alice)).expect("hide Alice");
    assert!(!session.markup_filter().is_author_visible("Alice"));
    assert!(session.markup_filter().is_author_visible("Bob"));

    let hide_bob = toggle_reviewer_filter_payload(session.markup_filter(), "Bob");
    execute_slot(&mut session, "review.show_markup", Some(hide_bob)).expect("hide Bob");
    assert!(!session.markup_filter().is_author_visible("Alice"));
    assert!(!session.markup_filter().is_author_visible("Bob"));

    let show_alice = toggle_reviewer_filter_payload(session.markup_filter(), "Alice");
    execute_slot(&mut session, "review.show_markup", Some(show_alice)).expect("show Alice");
    assert!(session.markup_filter().is_author_visible("Alice"));
    assert!(!session.markup_filter().is_author_visible("Bob"));

    let clear_all = clear_reviewer_filter_payload();
    execute_slot(&mut session, "review.show_markup", Some(clear_all)).expect("clear all");
    assert!(session.markup_filter().hidden_authors.is_empty());
    assert!(session.markup_filter().is_author_visible("Bob"));
}

#[test]
fn dropdown_scroll_threshold_suppresses_scrollbars_on_short_menus() {
    assert_eq!(
        super::slot_icon("text.superscript"),
        gpui_kit::assets::IconName::Superscript
    );
    assert_eq!(
        super::slot_icon("text.subscript"),
        gpui_kit::assets::IconName::Subscript
    );
    assert!(!super::should_dropdown_scroll(0, 40));
    assert!(!super::should_dropdown_scroll(16, 40));
    assert!(!super::should_dropdown_scroll(40, 40));
    assert!(super::should_dropdown_scroll(41, 40));
}

#[test]
fn design_theme_preset_detection_and_icons_cover_all_presets() {
    use rocx_commands::{THEME_PRESETS, execute_slot};

    let mut session = EditorSession::new_blank(SessionConfig::default()).expect("blank");
    assert_eq!(
        super::active_theme_preset_ids(session.package()),
        (None, None)
    );

    for preset in THEME_PRESETS {
        execute_slot(
            &mut session,
            "design.themes",
            Some(serde_json::Value::String(preset.id.to_owned())),
        )
        .expect("apply theme slot");
        assert_eq!(
            super::active_theme_preset_ids(session.package()),
            (Some(preset.id), Some(preset.id))
        );
    }

    assert_eq!(super::parse_rgb_hex_u24("90C226"), 0x90C226);
    assert_eq!(super::parse_rgb_hex_u24("invalid"), 0x4472C4);

    for slot_id in [
        "design.themes",
        "design.colors",
        "design.fonts",
        "edit.pasteSpecial",
        "edit.pastePlain",
        "format.font",
        "format.paragraph",
        "format.tabs",
        "format.bordersAndShading",
        "insert.dropCap",
        "insert.watermark",
        "design.pageColor",
        "design.pageBorders",
        "layout.columns",
        "layout.lineNumbers",
        "layout.paragraphComposer",
        "insert.sectionBreakEvenPage",
        "insert.sectionBreakOddPage",
    ] {
        assert_ne!(
            super::slot_icon(slot_id),
            gpui_kit::assets::IconName::SlidersHorizontal,
            "`{slot_id}` must map to an explicit Lucide icon"
        );
    }
    assert_eq!(
        super::slot_icon("image.crop"),
        gpui_kit::assets::IconName::Crop
    );
}

#[test]
fn color_swatch_preview_target_maps_text_and_highlight_swatches_cleanly() {
    use crate::ui::live_preview::LivePreviewTarget;

    assert_eq!(
        super::color_swatch_preview_target("text.color", "auto"),
        Some(LivePreviewTarget::TextColor {
            hex: Some("auto".to_owned()),
        })
    );
    assert_eq!(
        super::color_swatch_preview_target("text.color", "C00000"),
        Some(LivePreviewTarget::TextColor {
            hex: Some("C00000".to_owned()),
        })
    );
    assert_eq!(
        super::color_swatch_preview_target("text.highlight", "none"),
        Some(LivePreviewTarget::HighlightColor { color: None })
    );
    assert_eq!(
        super::color_swatch_preview_target("text.highlight", "yellow"),
        Some(LivePreviewTarget::HighlightColor {
            color: Some("yellow".to_owned()),
        })
    );
    assert_eq!(
        super::color_swatch_preview_target("paragraph.shading", "FFF2CC"),
        None
    );
}

#[test]
fn ui_theme_presets_and_icons_use_expected_lucide_variants() {
    use gpui_kit::assets::IconName;
    use rocx_contracts::UiThemePreference;
    use rocx_i18n::{Locale, catalog};

    assert_eq!(super::slot_icon("view.theme"), IconName::Contrast);
    assert_eq!(super::slot_icon("view.darkCanvas"), IconName::Moon);
    assert_eq!(super::slot_icon("view.gridlines"), IconName::Grid3x3);
    assert_eq!(super::slot_icon("view.snapToGrid"), IconName::Magnet);
    assert_eq!(super::slot_icon("view.baselineGrid"), IconName::Baseline);
    assert_eq!(super::slot_icon("view.boundaries"), IconName::SquareDashed);
    assert_eq!(
        super::slot_icon("view.gridConfig"),
        IconName::RulerDimensionLine
    );
    for &pt in super::GRID_SPACING_PRESETS_PT {
        assert!((4.0..=144.0).contains(&pt));
    }
    for &pt in super::BASELINE_STEP_PRESETS_PT {
        assert!((4.0..=144.0).contains(&pt));
    }
    assert_eq!(
        super::ui_theme_icon(UiThemePreference::System),
        IconName::Monitor
    );
    assert_eq!(
        super::ui_theme_icon(UiThemePreference::Light),
        IconName::Sun
    );
    assert_eq!(
        super::ui_theme_icon(UiThemePreference::Dark),
        IconName::Moon
    );
    assert_eq!(
        super::ui_theme_icon(UiThemePreference::HighContrastDark),
        IconName::Contrast
    );

    for loc in Locale::ALL {
        let presets = super::ui_theme_presets(catalog(loc));
        assert_eq!(presets.len(), 4);
        assert_eq!(presets[0].0, "system");
        assert_eq!(presets[1].0, "light");
        assert_eq!(presets[2].0, "dark");
        assert_eq!(presets[3].0, "highContrastDark");
        assert!(presets.iter().all(|(_, _, _, lbl)| !lbl.starts_with("??")));
    }
}

#[test]
fn format_painter_double_click_triggers_sticky_mode_and_new_icons_use_lucide() {
    use gpui_kit::{ClickEvent, MouseClickEvent, MouseDownEvent, MouseUpEvent, TouchClickEvent};
    use serde_json::json;

    let single = ClickEvent::Mouse(MouseClickEvent {
        down: MouseDownEvent {
            click_count: 1,
            ..Default::default()
        },
        up: MouseUpEvent {
            click_count: 1,
            ..Default::default()
        },
    });
    let double = ClickEvent::Mouse(MouseClickEvent {
        down: MouseDownEvent {
            click_count: 2,
            ..Default::default()
        },
        up: MouseUpEvent {
            click_count: 2,
            ..Default::default()
        },
    });
    let touch_double = ClickEvent::Touch(TouchClickEvent {
        tap_count: 2,
        ..Default::default()
    });

    assert_eq!(
        super::slot_click_params_for_event("edit.formatPainter", &single, None),
        None
    );
    assert_eq!(
        super::slot_click_params_for_event("edit.formatPainter", &double, None),
        Some(json!({ "sticky": true }))
    );
    assert_eq!(
        super::slot_click_params_for_event("edit.formatPainter", &touch_double, None),
        Some(json!({ "sticky": true }))
    );
    assert_eq!(
        super::slot_click_params_for_event("edit.copy", &double, None),
        None
    );
    assert_eq!(
        super::slot_icon("style.updateFromSelection"),
        gpui_kit::assets::IconName::RotateCw
    );
    assert_eq!(
        super::slot_icon("table.editTableStyle"),
        gpui_kit::assets::IconName::Table2
    );
}

#[test]
fn image_adjust_slots_and_color_mode_presets_resolve_across_all_locales() {
    for slot_id in ["image.colorMode", "image.compress", "image.resetEffects"] {
        assert_ne!(
            super::slot_icon(slot_id),
            gpui_kit::assets::IconName::SlidersHorizontal,
            "`{slot_id}` must map to an explicit Lucide icon"
        );
    }
    for loc in Locale::ALL {
        let presets = super::image_color_mode_presets(catalog(loc));
        assert_eq!(presets.len(), 6);
        assert_eq!(presets[0].0, "normal");
        assert_eq!(presets[5].0, "invert");
        assert!(
            presets
                .iter()
                .all(|(_, label)| !label.starts_with("??") && !label.is_empty())
        );
    }
}

#[test]
fn m18_form_slots_have_explicit_lucide_icons() {
    for slot_id in [
        "insert.contentControl",
        "form.properties",
        "form.designMode",
        "form.prevField",
        "form.nextField",
        "form.validateAll",
        "form.removeControl",
    ] {
        assert_ne!(
            super::slot_icon(slot_id),
            gpui_kit::assets::IconName::SlidersHorizontal,
            "`{slot_id}` must map to an explicit Lucide 1.5px icon"
        );
    }
}

#[test]
fn m19_proofing_slots_have_explicit_lucide_icons() {
    for slot_id in [
        "layout.hyphenation",
        "tools.thesaurus",
        "tools.dictionaries",
    ] {
        assert_ne!(
            super::slot_icon(slot_id),
            gpui_kit::assets::IconName::SlidersHorizontal,
            "`{slot_id}` must map to an explicit Lucide 1.5px icon"
        );
    }
}

#[test]
fn editor_mode_menu_options_reflect_active_mode_and_protection() {
    use gpui_kit::assets::IconName;
    use rocx_commands::{CommandRequest, execute_slot};
    use rocx_contracts::{CommandId, EditorMode};
    use serde_json::json;

    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    let edit_opts = super::editor_mode_menu_options(&session);
    assert_eq!(edit_opts.len(), 3);
    assert_eq!(edit_opts[0].mode, EditorMode::Editing);
    assert_eq!(edit_opts[0].icon, IconName::Pencil);
    assert!(edit_opts[0].active && edit_opts[0].enabled);
    assert_eq!(edit_opts[1].mode, EditorMode::Reviewing);
    assert_eq!(edit_opts[1].icon, IconName::FilePenLine);
    assert!(!edit_opts[1].active && edit_opts[1].enabled);
    assert_eq!(edit_opts[2].mode, EditorMode::Viewing);
    assert_eq!(edit_opts[2].icon, IconName::Eye);
    assert!(!edit_opts[2].active && edit_opts[2].enabled);

    // Localized labels and descriptions exist cleanly across locales.
    for loc in Locale::ALL {
        session.set_locale(loc);
        for opt in super::editor_mode_menu_options(&session) {
            assert!(!opt.label.is_empty() && !opt.label.starts_with("??"));
            assert!(!opt.description.is_empty() && !opt.description.starts_with("??"));
        }
    }
    session.set_locale(Locale::En);

    // Switching via slot highlights Reviewing / Viewing accurately.
    execute_slot(&mut session, "view.editorMode", Some(json!("reviewing"))).unwrap();
    let rev_opts = super::editor_mode_menu_options(&session);
    assert!(!rev_opts[0].active && rev_opts[1].active && !rev_opts[2].active);

    execute_slot(&mut session, "view.editorMode", Some(json!("viewing"))).unwrap();
    let view_opts = super::editor_mode_menu_options(&session);
    assert!(!view_opts[0].active && !view_opts[1].active && view_opts[2].active);

    // TrackedChanges protection disables Editing while keeping Reviewing & Viewing enabled.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "trackedChanges", "enforced": true }),
        ))
        .unwrap();
    let tracked_opts = super::editor_mode_menu_options(&session);
    assert!(!tracked_opts[0].enabled);
    assert!(tracked_opts[0].disabled_reason.is_some());
    assert!(tracked_opts[1].enabled);
    assert!(tracked_opts[2].enabled);

    // ReadOnly protection enforces Viewing and disables Editing & Reviewing.
    session
        .execute_command(CommandRequest::new(
            CommandId::new("review.setDocumentProtection").unwrap(),
            json!({ "edit": "readOnly", "enforced": true }),
        ))
        .unwrap();
    let ro_opts = super::editor_mode_menu_options(&session);
    assert!(!ro_opts[0].enabled && !ro_opts[1].enabled && ro_opts[2].enabled);
    assert!(ro_opts[2].active);
    assert_eq!(super::slot_icon("view.editorMode"), IconName::Pencil);
}

#[test]
fn issue10_all_button_slots_have_explicit_lucide_icons() {
    for desc in rocx_commands::SLOT_REGISTRY {
        if desc.shape == rocx_commands::SlotShape::Icon {
            let icon = super::slot_icon(desc.id);
            assert_ne!(
                icon,
                gpui_kit::assets::IconName::SlidersHorizontal,
                "icon slot `{}` fell back to default SlidersHorizontal icon",
                desc.id
            );
        }
    }
    assert_eq!(
        super::slot_icon("paragraph.lineSpacing"),
        gpui_kit::assets::IconName::ListChevronsUpDown
    );
    assert_eq!(
        super::slot_icon("paragraph.borders"),
        gpui_kit::assets::IconName::Grid3x3
    );
    assert_eq!(
        super::slot_icon("table.rowHeight"),
        gpui_kit::assets::IconName::Rows3
    );
    assert_eq!(
        super::slot_icon("window.newWindow"),
        gpui_kit::assets::IconName::AppWindow
    );
    assert_eq!(
        super::slot_icon("help.onlineHelp"),
        gpui_kit::assets::IconName::CircleQuestionMark
    );
    assert_eq!(
        super::slot_icon("help.howTo"),
        gpui_kit::assets::IconName::BookOpenText
    );
    assert_eq!(
        super::slot_icon("help.checkForUpdates"),
        gpui_kit::assets::IconName::RefreshCw
    );
    assert_eq!(
        super::slot_icon("help.about"),
        gpui_kit::assets::IconName::Info
    );
    assert_eq!(
        super::slot_icon("file.exit"),
        gpui_kit::assets::IconName::LogOut
    );
    assert_eq!(
        super::slot_icon("tools.fontViewer"),
        gpui_kit::assets::IconName::ALargeSmall
    );
    assert_eq!(
        super::slot_icon("tools.mailMerge"),
        gpui_kit::assets::IconName::FileOutput
    );
}

#[test]
fn step_preset_f32_and_f64_step_exact_intermediate_and_boundary_values() {
    let fonts = super::font_size_presets();
    assert_eq!(super::step_preset_f32(fonts, 11.0, 1), 12.0);
    assert_eq!(super::step_preset_f32(fonts, 11.0, -1), 10.0);
    // Intermediate non-preset value jumps to next/prev preset cleanly
    assert_eq!(super::step_preset_f32(fonts, 11.5, 1), 12.0);
    assert_eq!(super::step_preset_f32(fonts, 11.5, -1), 11.0);
    // Shift (2x preset step) and boundary clamping
    assert_eq!(super::step_preset_f32(fonts, 11.0, 2), 14.0);
    assert_eq!(super::step_preset_f32(fonts, 8.0, -1), 8.0);
    assert_eq!(super::step_preset_f32(fonts, 72.0, 2), 72.0);

    let lines = super::line_spacing_multiples_slice();
    assert_eq!(super::step_preset_f64(lines, 1.15, 1), 1.5);
    assert_eq!(super::step_preset_f64(lines, 1.15, -1), 1.0);
}

#[test]
fn ribbon_compact_sizing_partition_and_icon_only_labels_behave_consistently() {
    use super::{
        MAX_RIBBON_STYLE_CHIPS, RIBBON_ICON_BUTTON_PX, RIBBON_TALL_BUTTON_PX, StyleQuickPick,
        partition_style_gallery_rows, should_show_button_label,
    };

    const {
        assert!(RIBBON_ICON_BUTTON_PX < 36.0);
    }
    assert_eq!(RIBBON_TALL_BUTTON_PX, 2.0 * RIBBON_ICON_BUTTON_PX + 2.0);

    let make_chip = |idx: usize| StyleQuickPick {
        style_id: format!("s{idx}"),
        display_name: format!("Style {idx}"),
        font_family: None,
        font_size_pt: 11.0,
        bold: false,
        italic: false,
        color_rgb: None,
        is_heading: false,
        ui_priority: idx as u32,
    };

    let empty: Vec<StyleQuickPick> = Vec::new();
    let (t0, b0) = partition_style_gallery_rows(&empty);
    assert!(t0.is_empty() && b0.is_empty());

    let one = vec![make_chip(0)];
    let (t1, b1) = partition_style_gallery_rows(&one);
    assert_eq!(t1.len(), 1);
    assert!(b1.is_empty());

    let three: Vec<_> = (0..3).map(make_chip).collect();
    let (t3, b3) = partition_style_gallery_rows(&three);
    assert_eq!(t3.len(), 3);
    assert!(b3.is_empty());

    let four: Vec<_> = (0..4).map(make_chip).collect();
    let (t4, b4) = partition_style_gallery_rows(&four);
    assert_eq!(t4.len(), 3);
    assert_eq!(b4.len(), 1);

    let ten: Vec<_> = (0..10).map(make_chip).collect();
    let (t10, b10) = partition_style_gallery_rows(&ten);
    assert_eq!(t10.len(), 3);
    assert_eq!(b10.len(), 3);
    assert_eq!(t10.len() + b10.len(), MAX_RIBBON_STYLE_CHIPS);

    for icon_only in [
        "edit.paste",
        "edit.formatPainter",
        "comment.prev",
        "comment.next",
        "review.prev_change",
        "review.next_change",
        "headerFooter.prevSection",
        "headerFooter.nextSection",
    ] {
        assert!(!should_show_button_label(icon_only, false));
        assert!(!should_show_button_label(icon_only, true));
    }
    assert!(should_show_button_label("insert.hyperlink", false));
    assert!(!should_show_button_label("insert.hyperlink", true));
}

#[test]
fn master_subdoc_menu_entry_formats_resolved_path() {
    use std::path::Path;

    use rocx_store::MasterSubDocEntry;

    let master_path = if cfg!(windows) {
        Path::new(r"C:\Books\Thesis\master.docx")
    } else {
        Path::new("/books/thesis/master.docx")
    };
    let expected_nested_dir = if cfg!(windows) {
        r"C:\Books\Thesis\chapters".to_owned()
    } else {
        "/books/thesis/chapters".to_owned()
    };

    let rel_entry = MasterSubDocEntry {
        rel_id: "rId1".to_owned(),
        target_path: "chapters/ch1.docx".to_owned(),
        node_id: NodeId(10),
        order: 0,
    };
    assert_eq!(
        super::format_master_subdoc_menu_entry(&rel_entry, Some(master_path)),
        ("ch1.docx".to_owned(), expected_nested_dir)
    );

    // Without saved master_source, relative directory stays visible.
    assert_eq!(
        super::format_master_subdoc_menu_entry(&rel_entry, None),
        ("ch1.docx".to_owned(), "chapters".to_owned())
    );

    // Bare filename without directory yields empty line 2.
    let bare_entry = MasterSubDocEntry {
        rel_id: "rId2".to_owned(),
        target_path: "ch2.docx".to_owned(),
        node_id: NodeId(11),
        order: 1,
    };
    assert_eq!(
        super::format_master_subdoc_menu_entry(&bare_entry, None),
        ("ch2.docx".to_owned(), String::new())
    );

    // Scrollable threshold (> 8 items) enables 280px cap and 16px right gutter.
    assert_eq!(super::master_subdoc_menu_scroll_params(8), (None, 0.0));
    assert_eq!(
        super::master_subdoc_menu_scroll_params(9),
        (Some(280.0), 16.0)
    );
}

#[test]
fn borders_menu_targets_and_payloads_match_context_and_styles() {
    use super::{
        BORDER_STYLE_OPTIONS, BorderTargetIcon, border_target_payload, border_targets_for_context,
        normalize_border_style,
    };

    let para_targets = border_targets_for_context(false);
    assert!(!para_targets.contains(&BorderTargetIcon::Inside));
    assert_eq!(para_targets.len(), 6);
    assert_eq!(
        para_targets,
        vec![
            BorderTargetIcon::Top,
            BorderTargetIcon::Bottom,
            BorderTargetIcon::Left,
            BorderTargetIcon::Right,
            BorderTargetIcon::Outside,
            BorderTargetIcon::None,
        ]
    );

    let table_targets = border_targets_for_context(true);
    assert!(table_targets.contains(&BorderTargetIcon::Inside));
    assert_eq!(table_targets.len(), 7);

    assert_eq!(normalize_border_style("unknown"), "single");
    for &(style, key) in BORDER_STYLE_OPTIONS {
        assert_eq!(normalize_border_style(style), style);
        assert!(key.starts_with("table.borderStyles."));

        let p_outside = border_target_payload(BorderTargetIcon::Outside, false, style);
        let p_edges = p_outside["edges"].as_array().unwrap();
        assert_eq!(p_edges.len(), 4);
        assert!(p_edges.iter().all(|e| e["val"] == style));

        let t_inside = border_target_payload(BorderTargetIcon::Inside, true, style);
        let t_borders = t_inside["borders"].as_array().unwrap();
        assert_eq!(t_borders.len(), 2);
        assert_eq!(t_borders[0]["edge"], "insideH");
        assert_eq!(t_borders[1]["edge"], "insideV");
        assert!(t_borders.iter().all(|b| b["val"] == style));
    }

    let p_none = border_target_payload(BorderTargetIcon::None, false, "dashed");
    assert_eq!(p_none["edges"].as_array().unwrap().len(), 0);

    let t_none = border_target_payload(BorderTargetIcon::None, true, "thick");
    let t_none_borders = t_none["borders"].as_array().unwrap();
    assert_eq!(t_none_borders.len(), 6);
    assert!(
        t_none_borders
            .iter()
            .all(|b| b["val"] == "none" && b["sizeEighthsPt"] == 0)
    );

    let t_top = border_target_payload(BorderTargetIcon::Top, true, "thick");
    assert_eq!(t_top["borders"][0]["edge"], "top");
    assert_eq!(t_top["borders"][0]["val"], "thick");
    assert_eq!(t_top["borders"][0]["sizeEighthsPt"], 12);
}

#[test]
fn font_sizes_round_and_clamp_to_supported_range() {
    use super::format_font_size_value;

    assert_eq!(format_font_size_value(11.0), "11");
    assert_eq!(format_font_size_value(283.4646), "283.5");
    assert_eq!(format_font_size_value(150.0), "150");
    assert_eq!(format_font_size_value(f32::NAN), "11");
    assert_eq!(format_font_size_value(2000.0), "1638");
    assert_eq!(format_font_size_value(0.2), "1");
}
