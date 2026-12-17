use rocx_commands::{SLOT_REGISTRY, slot_descriptor};

use super::{
    FeatureGroup, FeatureVisibility, OnboardingPreset, feature_group_for_classic_toolbar,
    feature_group_for_command, feature_group_for_dialog, feature_group_for_goto_target,
    feature_group_for_navigator_kind, feature_group_for_panel, feature_group_for_slot,
    feature_group_for_symbol_category,
};
use crate::state::{ActiveDialog, ActivePanel};
use crate::ui::dialogs::shell_dialogs::{GoToTargetKind, SymbolCategory};
use crate::ui::object_navigator::NavigatorObjectKind;

#[test]
fn serde_defaults_existing_profiles_as_onboarded_and_all_enabled() {
    let legacy: FeatureVisibility = serde_json::from_str("{}").expect("empty object parses");
    assert!(legacy.onboarding_completed);
    assert_eq!(legacy.enabled_count(), FeatureGroup::ALL.len());
    assert_eq!(legacy.matching_preset(), Some(OnboardingPreset::Full));

    let partial: FeatureVisibility =
        serde_json::from_str(r#"{"onboardingCompleted":false,"math":false}"#)
            .expect("partial object parses");
    assert!(!partial.onboarding_completed);
    assert!(!partial.is_enabled(FeatureGroup::Math));
    assert!(partial.is_enabled(FeatureGroup::Scientific));
    assert_eq!(partial.enabled_count(), 13);

    let first_run = FeatureVisibility::new_first_run();
    assert!(!first_run.onboarding_completed);
    assert_eq!(first_run.enabled_count(), 14);
}

#[test]
fn presets_and_set_enabled_cover_all_groups() {
    let minimal = FeatureVisibility::from_preset(OnboardingPreset::Minimal);
    assert!(minimal.onboarding_completed);
    assert_eq!(minimal.enabled_count(), 0);
    assert_eq!(minimal.matching_preset(), Some(OnboardingPreset::Minimal));

    let business = FeatureVisibility::from_preset(OnboardingPreset::Business);
    assert_eq!(business.matching_preset(), Some(OnboardingPreset::Business));
    assert!(business.is_enabled(FeatureGroup::Reviewing));
    assert!(business.is_enabled(FeatureGroup::SecurityPrivacy));
    assert!(!business.is_enabled(FeatureGroup::Math));

    let academic = FeatureVisibility::from_preset(OnboardingPreset::Academic);
    assert_eq!(academic.matching_preset(), Some(OnboardingPreset::Academic));
    assert!(academic.is_enabled(FeatureGroup::Scientific));
    assert!(academic.is_enabled(FeatureGroup::LargeDocuments));
    assert!(academic.is_enabled(FeatureGroup::Math));
    assert!(!academic.is_enabled(FeatureGroup::Forms));

    let mut custom = academic;
    custom.set_enabled(FeatureGroup::Forms, true);
    assert_eq!(custom.matching_preset(), None);

    for group in FeatureGroup::ALL {
        assert!(!group.label_key().is_empty());
        assert!(!group.description_key().is_empty());
        assert!(!group.question_key().is_empty());
        assert!(matches!(group.wizard_step(), 2 | 3));
        let _ = group.icon();
        let mut single = FeatureVisibility::minimal();
        single.set_enabled(group, true);
        assert!(single.is_enabled(group));
        assert_eq!(single.enabled_count(), 1);
    }

    for preset in OnboardingPreset::ALL {
        assert!(!preset.label_key().is_empty());
        assert!(!preset.description_key().is_empty());
        let _ = preset.icon();
    }
}

#[test]
fn all_mapped_slots_exist_in_slot_registry_and_roundtrip_visibility() {
    let known_slots: &[&str] = &[
        "bibliography.insertCitation",
        "bibliography.manageSources",
        "bibliography.style",
        "bibliography.insertBibliography",
        "insert.footnote",
        "insert.endnote",
        "insert.caption",
        "insert.tableOfFigures",
        "insert.crossReference",
        "fields.updateAll",
        "tools.compliance",
        "master.manage",
        "master.convertToMaster",
        "view.bookView",
        "paragraph.chapterNumbering",
        "insert.sectionBreakEvenPage",
        "insert.sectionBreakOddPage",
        "headerFooter.differentOddEven",
        "headerFooter.prevSection",
        "headerFooter.nextSection",
        "headerFooter.linkToPrevious",
        "insert.toc",
        "insert.markIndexEntry",
        "insert.markTcEntry",
        "insert.index",
        "index.applyConcordance",
        "view.outlineView",
        "outline.promote",
        "outline.demote",
        "outline.demoteToBody",
        "outline.moveUp",
        "outline.moveDown",
        "tools.language",
        "tools.dictionaries",
        "view.direction",
        "view.setLocale",
        "table.editTableStyle",
        "table.formula",
        "table.sort",
        "table.convertTextToTable",
        "table.convertTableToText",
        "insert.contentControl",
        "form.properties",
        "form.designMode",
        "form.prevField",
        "form.nextField",
        "form.validateAll",
        "form.removeControl",
        "insert.equation",
        "equation.edit",
        "equation.fraction",
        "equation.sqrt",
        "equation.integral",
        "equation.sum",
        "equation.matrix",
        "equation.brackets",
        "equation.superscript",
        "equation.subscript",
        "equation.remove",
        "insert.smartArt",
        "insert.barcode",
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
        "version.history",
        "version.save_named",
        "compare.documents",
        "review.merge",
        "review.protectDocument",
        "review.inspectPrivacy",
        "review.redact",
        "insert.shape",
        "insert.textBox",
        "shape.properties",
        "shape.fillColor",
        "shape.outlineColor",
        "shape.outlineDash",
        "shape.editText",
        "shape.linkTextBox",
        "shape.unlinkTextBox",
        "shape.wrap",
        "shape.rotateClockwise",
        "shape.flipHorizontal",
        "shape.flipVertical",
        "shape.resize",
        "shape.delete",
        "insert.oleObject",
        "insert.media",
        "design.themes",
        "design.colors",
        "design.fonts",
        "insert.watermark",
        "design.pageColor",
        "design.pageBorders",
        "layout.columns",
        "layout.lineNumbers",
        "layout.hyphenation",
        "layout.paragraphComposer",
        "insert.dropCap",
        "view.gridlines",
        "view.snapToGrid",
        "view.baselineGrid",
        "view.boundaries",
        "view.gridConfig",
        "view.splitView",
        "view.splitSideBySide",
        "tools.fontViewer",
        "styles.new",
        "styles.modify",
        "style.updateFromSelection",
        "styles.manage",
        "styles.inspector",
        "view.styleSpotlight",
        "file.newFromTemplate",
        "file.updateAttachedTemplate",
        "file.exportMarkdown",
        "file.exportOdt",
        "file.exportFodt",
        "file.exportHwpx",
        "file.exportRtf",
        "file.exportTxt",
        "file.exportHtml",
        "file.exportEpub",
        "file.exportMulti",
    ];

    let minimal = FeatureVisibility::minimal();
    for &slot_id in known_slots {
        assert!(
            slot_descriptor(slot_id).is_some(),
            "mapped slot `{slot_id}` missing from SLOT_REGISTRY"
        );
        assert!(
            feature_group_for_slot(slot_id).is_some(),
            "slot `{slot_id}` should map to a FeatureGroup"
        );
        assert!(!minimal.is_slot_visible(slot_id));
    }

    // Core slots remain visible even under minimal preset.
    for core in [
        "file.new",
        "file.open",
        "file.save",
        "file.exportPdf",
        "file.print",
        "text.bold",
        "insert.table",
        "insert.image",
        "app.settings",
    ] {
        assert!(
            SLOT_REGISTRY.iter().any(|s| s.id == core),
            "core slot `{core}` missing"
        );
        assert!(minimal.is_slot_visible(core));
    }
}

#[test]
fn panel_and_dialog_mappings_work() {
    let minimal = FeatureVisibility::minimal();
    assert!(!minimal.is_panel_visible(ActivePanel::Comments));
    assert!(!minimal.is_panel_visible(ActivePanel::Styles));
    assert!(minimal.is_panel_visible(ActivePanel::Navigation));
    assert!(minimal.is_panel_visible(ActivePanel::TableSettings));
    assert_eq!(
        feature_group_for_panel(ActivePanel::VersionHistory),
        Some(FeatureGroup::Reviewing)
    );

    assert!(!minimal.is_dialog_visible(ActiveDialog::Equation));
    assert!(!minimal.is_dialog_visible(ActiveDialog::Compliance));
    assert!(minimal.is_dialog_visible(ActiveDialog::Settings));
    assert!(minimal.is_dialog_visible(ActiveDialog::OnboardingWizard));
    assert_eq!(
        feature_group_for_dialog(ActiveDialog::Redaction),
        Some(FeatureGroup::SecurityPrivacy)
    );
    assert!(!minimal.is_dialog_visible(ActiveDialog::ConvertToMasterPrompt));
    assert!(!minimal.is_dialog_visible(ActiveDialog::ConvertToMasterDocument));
    assert!(!minimal.is_dialog_visible(ActiveDialog::MultiOpenPrompt));
    assert!(!minimal.is_dialog_visible(ActiveDialog::MasterApplyTemplate));
    assert_eq!(
        feature_group_for_dialog(ActiveDialog::ConvertToMasterPrompt),
        Some(FeatureGroup::LargeDocuments)
    );
    assert_eq!(
        feature_group_for_dialog(ActiveDialog::ConvertToMasterDocument),
        Some(FeatureGroup::LargeDocuments)
    );
    assert_eq!(
        feature_group_for_dialog(ActiveDialog::MultiOpenPrompt),
        Some(FeatureGroup::LargeDocuments)
    );
    assert_eq!(
        feature_group_for_dialog(ActiveDialog::MasterApplyTemplate),
        Some(FeatureGroup::LargeDocuments)
    );
}

#[test]
fn command_navigator_and_toolbar_mappings_work() {
    let minimal = FeatureVisibility::minimal();
    assert!(!minimal.is_command_visible("review.toggleTrackChanges"));
    assert!(!minimal.is_command_visible("insert.equation"));
    assert!(minimal.is_command_visible("text.bold"));
    assert_eq!(
        feature_group_for_command("comment.create"),
        Some(FeatureGroup::Reviewing)
    );
    assert!(!minimal.is_command_visible("master.convertToMaster"));
    assert_eq!(
        feature_group_for_command("master.convertToMaster"),
        Some(FeatureGroup::LargeDocuments)
    );
    assert!(!minimal.is_command_visible("master.applyTemplateToAll"));
    assert_eq!(
        feature_group_for_slot("master.applyTemplateToAll"),
        Some(FeatureGroup::LargeDocuments)
    );
    assert_eq!(
        feature_group_for_command("master.applyTemplateToAll"),
        Some(FeatureGroup::LargeDocuments)
    );

    assert!(!minimal.is_navigator_kind_visible(NavigatorObjectKind::Citations));
    assert!(minimal.is_navigator_kind_visible(NavigatorObjectKind::Tables));
    assert_eq!(
        feature_group_for_navigator_kind(NavigatorObjectKind::SmartArt),
        Some(FeatureGroup::SmartGraphics)
    );

    assert!(!minimal.is_goto_target_visible(GoToTargetKind::Comment));
    assert!(minimal.is_goto_target_visible(GoToTargetKind::Page));
    assert_eq!(
        feature_group_for_goto_target(GoToTargetKind::Footnote),
        Some(FeatureGroup::Scientific)
    );

    assert!(!minimal.is_symbol_category_visible(SymbolCategory::Math));
    assert!(minimal.is_symbol_category_visible(SymbolCategory::Common));
    assert_eq!(
        feature_group_for_symbol_category(SymbolCategory::Math),
        Some(FeatureGroup::Math)
    );

    assert!(!minimal.is_classic_toolbar_visible("reviewing"));
    assert!(minimal.is_classic_toolbar_visible("standard"));
    assert_eq!(
        feature_group_for_classic_toolbar("equation"),
        Some(FeatureGroup::Math)
    );
}
