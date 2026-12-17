use std::path::{Path, PathBuf};

#[test]
fn template_selector_covers_each_folder_with_a_unique_label() {
    let opts = super::template_language_options();
    let labels: std::collections::BTreeSet<_> = opts.iter().map(|(_, label)| label).collect();
    assert_eq!(
        labels.len(),
        crate::profile::TEMPLATE_LANGUAGE_SUBFOLDERS.len()
    );
    assert!(opts.iter().any(|(tag, _)| *tag == "en-GB"));
}

use rocx_commands::PathSandbox;

use crate::cli::parse_cli_args;
use crate::profile::DesktopSettings;
use crate::ui::ribbon::BackstageTemplateCard;

use super::{
    build_start_screen_model, build_start_screen_model_with_pins, format_badge_for_path,
    shorten_parent_path, should_open_start_screen_on_launch,
};

fn create_test_symlink(target: &Path, link: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        false
    }
}

#[test]
fn start_screen_launch_gate_bypasses_for_cli_file_template_control_or_disabled_setting() {
    let default_cli = parse_cli_args(["rocx".to_owned()]).expect("default cli");
    let enabled_settings = DesktopSettings::default();
    assert!(enabled_settings.show_start_screen);
    assert!(should_open_start_screen_on_launch(
        &default_cli,
        &enabled_settings
    ));

    let disabled_settings = DesktopSettings {
        show_start_screen: false,
        ..DesktopSettings::default()
    };
    assert!(!should_open_start_screen_on_launch(
        &default_cli,
        &disabled_settings
    ));

    let with_file = parse_cli_args(["rocx".to_owned(), "doc.docx".to_owned()]).expect("file cli");
    assert!(!should_open_start_screen_on_launch(
        &with_file,
        &enabled_settings
    ));

    let with_template = parse_cli_args([
        "rocx".to_owned(),
        "--new-from-template".to_owned(),
        "memo.dotx".to_owned(),
    ])
    .expect("template cli");
    assert!(!should_open_start_screen_on_launch(
        &with_template,
        &enabled_settings
    ));

    let with_no_start = parse_cli_args(["rocx".to_owned(), "--no-start-screen".to_owned()])
        .expect("no-start-screen cli");
    assert!(with_no_start.no_start_screen);
    assert!(!should_open_start_screen_on_launch(
        &with_no_start,
        &enabled_settings
    ));

    let with_control =
        parse_cli_args(["rocx".to_owned(), "--control".to_owned(), "7991".to_owned()])
            .expect("control cli");
    assert!(!should_open_start_screen_on_launch(
        &with_control,
        &enabled_settings
    ));

    let with_probe = parse_cli_args(["rocx".to_owned(), "--headless-probe".to_owned()])
        .expect("headless probe cli");
    assert!(!should_open_start_screen_on_launch(
        &with_probe,
        &enabled_settings
    ));
}

#[test]
fn start_screen_model_enforces_sandbox_filters_search_and_lists_templates() {
    let base = std::env::temp_dir().join("rocx-start-screen-test");
    let _ = std::fs::remove_dir_all(&base);
    let allowed_root = base.join("allowed");
    let blocked_root = base.join("blocked");
    std::fs::create_dir_all(&allowed_root).expect("mkdir allowed");
    std::fs::create_dir_all(&blocked_root).expect("mkdir blocked");

    let allowed_report = allowed_root.join("Quarterly_Report.docx");
    let allowed_notes = allowed_root.join("Meeting_Notes.odt");
    let blocked_secret = blocked_root.join("Secret_Plan.docx");
    std::fs::write(&allowed_report, b"docx").expect("write report");
    std::fs::write(&allowed_notes, b"odt").expect("write notes");
    std::fs::write(&blocked_secret, b"secret").expect("write secret");

    let symlink_in_root = allowed_root.join("Linked_Report.docx");
    let symlink_created = create_test_symlink(&allowed_report, &symlink_in_root);

    let allowed_tpl = allowed_root.join("AnnualMemo.dotx");
    let blocked_tpl = blocked_root.join("BlockedTpl.dotx");
    std::fs::write(&allowed_tpl, b"dotx").expect("write allowed tpl");
    std::fs::write(&blocked_tpl, b"dotx").expect("write blocked tpl");

    let mut recents = vec![
        allowed_report.clone(),
        allowed_notes.clone(),
        blocked_secret.clone(),
    ];
    if symlink_created {
        recents.push(symlink_in_root.clone());
    }

    let templates = vec![
        BackstageTemplateCard {
            title: "Normal".to_owned(),
            subtitle: "New".to_owned(),
            path: None,
            preview: None,
        },
        BackstageTemplateCard {
            title: "AnnualMemo".to_owned(),
            subtitle: allowed_tpl.display().to_string(),
            path: Some(allowed_tpl.clone()),
            preview: None,
        },
        BackstageTemplateCard {
            title: "BlockedTpl".to_owned(),
            subtitle: blocked_tpl.display().to_string(),
            path: Some(blocked_tpl.clone()),
            preview: None,
        },
    ];

    let confined = PathSandbox::confined(vec![allowed_root], Vec::new());
    let unfiltered = build_start_screen_model(&recents, &templates, &confined, "");
    assert_eq!(unfiltered.recent_items.len(), 2);
    assert!(
        !unfiltered
            .recent_items
            .iter()
            .any(|item| item.path == blocked_secret || item.path == symlink_in_root),
        "confined sandbox must hide out-of-root and symlinked recent files"
    );
    assert_eq!(unfiltered.template_items.len(), 2);
    assert!(
        !unfiltered
            .template_items
            .iter()
            .any(|item| item.path.as_ref() == Some(&blocked_tpl)),
        "confined sandbox must hide out-of-root templates"
    );

    let filtered = build_start_screen_model(&recents, &templates, &confined, "rEpOrT");
    assert_eq!(filtered.recent_items.len(), 1);
    assert_eq!(filtered.recent_items[0].path, allowed_report);
    assert_eq!(filtered.recent_items[0].format_badge, "DOCX");
    assert!(filtered.template_items.is_empty());

    let tpl_filtered = build_start_screen_model(&recents, &templates, &confined, "annualmemo");
    assert!(tpl_filtered.recent_items.is_empty());
    assert_eq!(tpl_filtered.template_items.len(), 1);
    assert_eq!(tpl_filtered.template_items[0].title, "AnnualMemo");

    let empty_filtered =
        build_start_screen_model(&recents, &templates, &confined, "no-such-match-xyz");
    assert!(empty_filtered.recent_items.is_empty());
    assert!(empty_filtered.template_items.is_empty());

    // Pinned items sort ahead of unpinned items while preserving relative order.
    let pinned_model = build_start_screen_model_with_pins(
        &recents,
        std::slice::from_ref(&allowed_notes),
        &templates,
        &confined,
        "",
    );
    assert_eq!(pinned_model.recent_items.len(), 2);
    assert_eq!(pinned_model.recent_items[0].path, allowed_notes);
    assert!(pinned_model.recent_items[0].pinned);
    assert_eq!(pinned_model.recent_items[1].path, allowed_report);
    assert!(!pinned_model.recent_items[1].pinned);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn start_screen_helpers_shorten_long_paths_and_extract_format_badges() {
    assert_eq!(format_badge_for_path(Path::new("doc.docx")), "DOCX");
    assert_eq!(format_badge_for_path(Path::new("tpl.dotx")), "DOTX");
    assert_eq!(format_badge_for_path(Path::new("notes.md")), "MD");
    assert_eq!(format_badge_for_path(Path::new("no_ext")), "DOC");
    assert_eq!(
        format_badge_for_path(Path::new("file.longextension")),
        "LONGEX"
    );

    let short = PathBuf::from("docs").join("report.docx");
    assert_eq!(shorten_parent_path(&short), "docs");

    let deep = PathBuf::from("alpha")
        .join("beta_directory_name")
        .join("gamma_directory_name")
        .join("delta_directory_name")
        .join("epsilon")
        .join("report.docx");
    let shortened = shorten_parent_path(&deep);
    assert!(shortened.contains('…'));
    assert!(shortened.contains("delta_directory_name"));
    assert!(shortened.contains("epsilon"));
}

#[test]
fn start_rail_entries_are_left_aligned_with_consistent_inset() {
    let entries = super::start_rail_entry_specs();
    assert!(entries.len() == 9);
    for entry in entries {
        assert!(entry.left_aligned, "{} must be left-aligned", entry.id);
        assert!(
            entry.left_inset_px >= 8,
            "{} must keep spacing from the left border",
            entry.id
        );
    }
}

#[test]
fn start_screen_recent_previews_and_save_settings_label_are_projected() {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use gpui_kit::RenderImage;
    use rocx_i18n::{Locale, catalog};

    use crate::ui::template_previews::TemplatePreviewEntry;

    let base = std::env::temp_dir().join(format!(
        "rocx-start-screen-preview-test-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&base);
    std::fs::create_dir_all(&base).expect("mkdir base");

    let doc_a = base.join("Alpha.docx");
    let doc_b = base.join("Beta.md");
    std::fs::write(&doc_a, b"alpha").expect("write a");
    std::fs::write(&doc_b, b"beta").expect("write b");

    let img = {
        let pixels = vec![0xAA_u8; 4 * 4 * 4];
        let buf = image::RgbaImage::from_raw(4, 4, pixels).expect("rgba");
        Arc::new(RenderImage::new(vec![image::Frame::new(buf)]))
    };

    let mut recent_previews = BTreeMap::new();
    recent_previews.insert(doc_a.clone(), TemplatePreviewEntry::Ready(img));
    recent_previews.insert(doc_b.clone(), TemplatePreviewEntry::Failed);

    let doc_c = base.join("Gamma.txt");
    std::fs::write(&doc_c, b"gamma").expect("write c");

    let model = super::build_start_screen_model_with_previews(
        &[doc_a.clone(), doc_b.clone(), doc_c.clone()],
        std::slice::from_ref(&doc_b),
        &recent_previews,
        &[],
        &PathSandbox::unrestricted(),
        "",
    );
    assert_eq!(model.recent_items.len(), 3);
    assert_eq!(model.recent_items[0].path, doc_b);
    assert!(matches!(
        model.recent_items[0].preview,
        Some(TemplatePreviewEntry::Failed)
    ));
    assert_eq!(model.recent_items[1].path, doc_a);
    assert!(matches!(
        model.recent_items[1].preview,
        Some(TemplatePreviewEntry::Ready(_))
    ));
    assert_eq!(model.recent_items[2].path, doc_c);
    assert!(model.recent_items[2].preview.is_none());

    let en = catalog(Locale::En).translate("startScreen.saveSettings");
    assert_eq!(en, "Save Settings");
    for locale in Locale::ALL {
        if locale != Locale::En {
            assert_ne!(
                catalog(locale).translate("startScreen.saveSettings"),
                en,
                "startScreen.saveSettings must be localized for {locale:?}"
            );
        }
    }

    let _ = std::fs::remove_dir_all(&base);
}
