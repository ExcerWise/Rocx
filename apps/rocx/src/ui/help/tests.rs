use gpui_kit::{Bounds, MouseButton, point, px, size};
use rocx_i18n::Locale;

use crate::state::{ActiveDialog, ActivePanel};

use super::{
    HELP_PRIORITY_CONTAINER, HELP_PRIORITY_CONTROL, HelpHitRegistry, HelpPickClickOutcome,
    HelpPickState, HelpTarget, WorkspaceHelpRegion, dialog_help_url, format_help_url_with_anchor,
    help_lang_code, how_to_help_url, online_help_url, panel_help_url, to_help_slug,
};

#[test]
fn to_help_slug_matches_site_route_generator() {
    assert_eq!(to_help_slug("text.bold"), "text-bold");
    assert_eq!(to_help_slug("BordersAndShading"), "borders-and-shading");
    assert_eq!(to_help_slug("StyleInspector"), "style-inspector");
    assert_eq!(to_help_slug("review.track_changes"), "review-track-changes");
    assert_eq!(to_help_slug("pt-BR / test!"), "pt-br-test");
    assert_eq!(to_help_slug("FindReplace"), "find-replace");
}

#[test]
fn help_lang_code_and_urls_cover_all_15_locales() {
    assert_eq!(online_help_url(Locale::En), "https://help.rocx.dev/?EN");
    assert_eq!(
        how_to_help_url(Locale::En),
        "https://help.rocx.dev/how-to/?EN"
    );
    assert_eq!(
        how_to_help_url(Locale::Ko),
        "https://help.rocx.dev/how-to/?KO"
    );
    assert_eq!(
        online_help_url(Locale::PtBr),
        "https://help.rocx.dev/?PT-BR"
    );
    assert_eq!(
        how_to_help_url(Locale::ZhCn),
        "https://help.rocx.dev/how-to/?ZH-CN"
    );
    for locale in Locale::ALL {
        let code = help_lang_code(locale);
        assert!(!code.is_empty());
        assert_eq!(code, code.to_ascii_uppercase());
        assert_eq!(
            online_help_url(locale),
            format!("https://help.rocx.dev/?{code}")
        );
        assert_eq!(
            how_to_help_url(locale),
            format!("https://help.rocx.dev/how-to/?{code}")
        );
    }
}

#[test]
fn all_dialogs_and_panels_resolve_expected_help_urls() {
    assert_eq!(dialog_help_url(ActiveDialog::None, Locale::En), None);
    assert_eq!(panel_help_url(ActivePanel::None, Locale::En), None);

    let all_dialogs: &[ActiveDialog] = &[
        ActiveDialog::Font,
        ActiveDialog::Paragraph,
        ActiveDialog::Tabs,
        ActiveDialog::BordersAndShading,
        ActiveDialog::PageSetup,
        ActiveDialog::TableProperties,
        ActiveDialog::SplitCell,
        ActiveDialog::ImageProperties,
        ActiveDialog::ImageCrop,
        ActiveDialog::ImageResize,
        ActiveDialog::Hyperlink,
        ActiveDialog::Bookmark,
        ActiveDialog::Equation,
        ActiveDialog::Watermark,
        ActiveDialog::FindReplace { replace: false },
        ActiveDialog::FindReplace { replace: true },
        ActiveDialog::WordCount,
        ActiveDialog::NewStyle,
        ActiveDialog::ModifyStyle,
        ActiveDialog::ManageStyles,
        ActiveDialog::TableStyle,
        ActiveDialog::Spelling,
        ActiveDialog::Compliance,
        ActiveDialog::ComplianceCorrect,
        ActiveDialog::Language,
        ActiveDialog::LanguagesOverview,
        ActiveDialog::Print,
        ActiveDialog::About,
        ActiveDialog::RecoveryPrompt,
        ActiveDialog::UnsavedChangesPrompt,
        ActiveDialog::CompareDocuments,
        ActiveDialog::SaveNamedVersion,
        ActiveDialog::MarkdownSaveLossPrompt,
        ActiveDialog::OdtSaveLossPrompt,
        ActiveDialog::PasteSpecial,
        ActiveDialog::PageBorders,
        ActiveDialog::ProtectDocument,
        ActiveDialog::Settings,
        ActiveDialog::InsertSymbol,
        ActiveDialog::GoTo,
        ActiveDialog::DocumentProperties,
        ActiveDialog::InsertTable,
        ActiveDialog::DropCap,
        ActiveDialog::LineNumbers,
        ActiveDialog::TableFormula,
        ActiveDialog::TableSort,
        ActiveDialog::ConvertTextTable {
            table_to_text: false,
        },
        ActiveDialog::ConvertTextTable {
            table_to_text: true,
        },
        ActiveDialog::MultilevelList,
        ActiveDialog::Caption,
        ActiveDialog::TableOfFigures,
        ActiveDialog::CrossReference,
        ActiveDialog::MarkIndexEntry,
        ActiveDialog::InsertIndex,
        ActiveDialog::ManageSources,
        ActiveDialog::InsertCitation,
        ActiveDialog::MasterDocument,
        ActiveDialog::MultiOpenPrompt,
        ActiveDialog::MasterApplyTemplate,
        ActiveDialog::ConvertToMasterPrompt,
        ActiveDialog::ConvertToMasterDocument,
        ActiveDialog::MarkTocEntry,
        ActiveDialog::CompressImage,
        ActiveDialog::InsertShape,
        ActiveDialog::ShapeProperties,
        ActiveDialog::ShapeResize,
        ActiveDialog::SmartArt,
        ActiveDialog::InsertBarcode,
        ActiveDialog::InsertMediaOle,
        ActiveDialog::ContentControl,
        ActiveDialog::Thesaurus,
        ActiveDialog::Hyphenation,
        ActiveDialog::MergeDocuments,
        ActiveDialog::PrivacyInspector,
        ActiveDialog::ExportRedactedPdf,
        ActiveDialog::ExportLossPrompt,
        ActiveDialog::ColorPicker,
        ActiveDialog::BatchExport,
        ActiveDialog::ImportNotices,
        ActiveDialog::FontViewer,
        ActiveDialog::MailMerge,
    ];
    for &dlg in all_dialogs {
        let url = dialog_help_url(dlg, Locale::De)
            .unwrap_or_else(|| panic!("missing help URL for {dlg:?}"));
        assert!(url.starts_with("https://help.rocx.dev/ui/dialog/"));
        assert!(url.ends_with("/?DE"));
    }

    let all_panels: &[ActivePanel] = &[
        ActivePanel::Navigation,
        ActivePanel::Styles,
        ActivePanel::StyleInspector,
        ActivePanel::Comments,
        ActivePanel::Reviewing,
        ActivePanel::VersionHistory,
        ActivePanel::ImageSettings,
        ActivePanel::TableSettings,
        ActivePanel::Redaction,
    ];
    for &panel in all_panels {
        let url = panel_help_url(panel, Locale::Fr)
            .unwrap_or_else(|| panic!("missing help URL for {panel:?}"));
        assert!(url.starts_with("https://help.rocx.dev/ui/pane/"));
        assert!(url.ends_with("/?FR"));
    }
}

#[test]
fn ribbon_classic_workspace_and_slot_routes_match_site_manifest() {
    assert_eq!(
        HelpTarget::RibbonTab("home").url(Locale::En).as_deref(),
        Some("https://help.rocx.dev/ui/ribbon/home/?EN")
    );
    assert_eq!(
        HelpTarget::RibbonGroup {
            tab_id: "home",
            group_id: "home.font",
        }
        .url(Locale::En)
        .as_deref(),
        Some("https://help.rocx.dev/ui/ribbon/home/font/?EN")
    );
    assert_eq!(
        HelpTarget::RibbonGroup {
            tab_id: "insert",
            group_id: "insert.headerFooter",
        }
        .url(Locale::En)
        .as_deref(),
        Some("https://help.rocx.dev/ui/ribbon/insert/header-footer/?EN")
    );
    assert_eq!(
        HelpTarget::ClassicMenu("help").url(Locale::En).as_deref(),
        Some("https://help.rocx.dev/ui/classic/menu/help/?EN")
    );
    assert_eq!(
        HelpTarget::ClassicToolbar("standard")
            .url(Locale::En)
            .as_deref(),
        Some("https://help.rocx.dev/ui/classic/toolbar/standard/?EN")
    );
    assert_eq!(
        HelpTarget::Qat.url(Locale::En).as_deref(),
        Some("https://help.rocx.dev/ui/qat/?EN")
    );
    assert_eq!(
        HelpTarget::StatusBar.url(Locale::En).as_deref(),
        Some("https://help.rocx.dev/ui/status-bar/?EN")
    );
    assert_eq!(
        HelpTarget::Slot("help.onlineHelp")
            .url(Locale::En)
            .as_deref(),
        Some("https://help.rocx.dev/?EN")
    );
    assert_eq!(
        HelpTarget::Slot("help.howTo").url(Locale::En).as_deref(),
        Some("https://help.rocx.dev/how-to/?EN")
    );
    assert_eq!(
        HelpTarget::Slot("text.bold").url(Locale::En).as_deref(),
        Some("https://help.rocx.dev/ui/control/text-bold/?EN")
    );

    for region in [
        WorkspaceHelpRegion::StartScreen,
        WorkspaceHelpRegion::DocumentLibrary,
        WorkspaceHelpRegion::FileBackstage,
        WorkspaceHelpRegion::DocumentCanvas,
        WorkspaceHelpRegion::Rulers,
        WorkspaceHelpRegion::MiniToolbar,
        WorkspaceHelpRegion::TableHandles,
        WorkspaceHelpRegion::Banners,
        WorkspaceHelpRegion::OutlineView,
        WorkspaceHelpRegion::PrintPreview,
        WorkspaceHelpRegion::SplitView,
        WorkspaceHelpRegion::KeyboardKeytips,
    ] {
        let url = HelpTarget::Workspace(region).url(Locale::En).unwrap();
        assert_eq!(
            url,
            format!("https://help.rocx.dev/ui/workspace/{}/?EN", region.slug())
        );
    }
}

#[test]
fn hit_registry_prefers_higher_priority_and_smaller_nested_bounds() {
    let reg = HelpHitRegistry::default();
    // Zero-sized bounds are ignored.
    reg.record(
        Bounds::new(point(px(0.0), px(0.0)), size(px(0.0), px(20.0))),
        HelpTarget::OnlineHome,
        HELP_PRIORITY_CONTROL,
        "zero".into(),
    );
    assert!(reg.hit_test(point(px(0.0), px(0.0))).is_none());

    reg.record(
        Bounds::new(point(px(0.0), px(0.0)), size(px(800.0), px(120.0))),
        HelpTarget::RibbonGroup {
            tab_id: "home",
            group_id: "home.font",
        },
        HELP_PRIORITY_CONTAINER,
        "Font".into(),
    );
    reg.record(
        Bounds::new(point(px(20.0), px(20.0)), size(px(32.0), px(32.0))),
        HelpTarget::Slot("text.bold"),
        HELP_PRIORITY_CONTROL,
        "Bold".into(),
    );
    reg.record(
        Bounds::new(point(px(20.0), px(20.0)), size(px(16.0), px(16.0))),
        HelpTarget::Slot("text.italic"),
        HELP_PRIORITY_CONTROL,
        "Italic".into(),
    );

    let inside_inner = reg.hit_test(point(px(24.0), px(24.0))).unwrap();
    assert_eq!(inside_inner.target, HelpTarget::Slot("text.italic"));

    let inside_group_only = reg.hit_test(point(px(200.0), px(40.0))).unwrap();
    assert_eq!(
        inside_group_only.target,
        HelpTarget::RibbonGroup {
            tab_id: "home",
            group_id: "home.font",
        }
    );

    assert!(reg.hit_test(point(px(900.0), px(40.0))).is_none());

    reg.clear();
    assert!(reg.hit_test(point(px(24.0), px(24.0))).is_none());
}

#[test]
fn help_pick_state_transitions_handle_hover_hit_miss_right_click_and_escape() {
    let reg = HelpHitRegistry::default();
    reg.record(
        Bounds::new(point(px(10.0), px(10.0)), size(px(40.0), px(24.0))),
        HelpTarget::Slot("text.bold"),
        HELP_PRIORITY_CONTROL,
        "Bold".into(),
    );

    let mut pick = HelpPickState::default();
    assert!(!pick.cancel());

    pick.enter(point(px(0.0), px(0.0)));
    assert!(pick.active);
    assert!(pick.hovered.is_none());

    pick.update_pointer(point(px(20.0), px(20.0)), &reg);
    assert_eq!(
        pick.hovered.as_ref().map(|h| h.target),
        Some(HelpTarget::Slot("text.bold"))
    );

    // Left click on target opens URL and exits pick mode.
    let outcome = pick.handle_mouse_down(
        MouseButton::Left,
        point(px(20.0), px(20.0)),
        &reg,
        Locale::En,
    );
    assert_eq!(
        outcome,
        HelpPickClickOutcome::OpenUrl("https://help.rocx.dev/ui/control/text-bold/?EN".to_owned())
    );
    assert!(!pick.active);

    // Right click on target cancels pick mode without opening a URL.
    pick.enter(point(px(20.0), px(20.0)));
    let right_outcome = pick.handle_mouse_down(
        MouseButton::Right,
        point(px(20.0), px(20.0)),
        &reg,
        Locale::En,
    );
    assert_eq!(right_outcome, HelpPickClickOutcome::Cancelled);
    assert!(!pick.active);

    // Left click outside any registered element cancels pick mode.
    pick.enter(point(px(500.0), px(500.0)));
    let miss_outcome = pick.handle_mouse_down(
        MouseButton::Left,
        point(px(500.0), px(500.0)),
        &reg,
        Locale::En,
    );
    assert_eq!(miss_outcome, HelpPickClickOutcome::Cancelled);
    assert!(!pick.active);

    // Escape cancellation returns true once, false when already inactive.
    pick.enter(point(px(0.0), px(0.0)));
    assert!(pick.cancel());
    assert!(!pick.cancel());
}

#[test]
fn format_help_url_with_anchor_puts_query_before_fragment() {
    assert_eq!(
        format_help_url_with_anchor(
            "/how-to/regular-expressions/",
            "greedy-quantifiers",
            Locale::En
        ),
        "https://help.rocx.dev/how-to/regular-expressions/?EN#greedy-quantifiers"
    );
    assert_eq!(
        format_help_url_with_anchor("how-to/regular-expressions/", "#anchors", Locale::PtBr),
        "https://help.rocx.dev/how-to/regular-expressions/?PT-BR#anchors"
    );
    assert_eq!(
        format_help_url_with_anchor("/how-to/regular-expressions/", "", Locale::De),
        "https://help.rocx.dev/how-to/regular-expressions/?DE"
    );
}
