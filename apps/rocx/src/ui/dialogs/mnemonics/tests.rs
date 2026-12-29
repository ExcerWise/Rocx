use gpui_kit::{Keystroke, Modifiers};
use rocx_commands::KeyPlatform;
use rocx_contracts::ShapeTemplateCategory;
use rocx_i18n::{Locale, catalog};

use crate::state::ActiveDialog;

use super::{
    DialogMnemonicAction, FontDialogTab, ImageDialogTab, InsertShapeSection, MediaOleTab,
    ParagraphDialogTab, TableAdvancedTab, collect_duplicate_mnemonics_in_locale, cycle_index_slice,
    cycle_insert_shape_section, cycle_table_properties_tab, is_dialog_ctrl_tab,
    mnemonic_entries_for_dialog, next_alt_mnemonic_reveal, resolve_dialog_mnemonic_label,
    resolve_mnemonic_action,
};

const ALL_DIALOGS: &[ActiveDialog] = &[
    ActiveDialog::Font,
    ActiveDialog::Paragraph,
    ActiveDialog::Tabs,
    ActiveDialog::BordersAndShading,
    ActiveDialog::PageBorders,
    ActiveDialog::PageSetup,
    ActiveDialog::TableProperties,
    ActiveDialog::SplitCell,
    ActiveDialog::TableFormula,
    ActiveDialog::TableSort,
    ActiveDialog::ConvertTextTable {
        table_to_text: false,
    },
    ActiveDialog::ConvertTextTable {
        table_to_text: true,
    },
    ActiveDialog::ImageProperties,
    ActiveDialog::ImageCrop,
    ActiveDialog::ImageResize,
    ActiveDialog::ShapeResize,
    ActiveDialog::CompressImage,
    ActiveDialog::InsertShape,
    ActiveDialog::ShapeProperties,
    ActiveDialog::SmartArt,
    ActiveDialog::InsertBarcode,
    ActiveDialog::InsertMediaOle,
    ActiveDialog::ContentControl,
    ActiveDialog::Hyperlink,
    ActiveDialog::Bookmark,
    ActiveDialog::Equation,
    ActiveDialog::Watermark,
    ActiveDialog::DropCap,
    ActiveDialog::LineNumbers,
    ActiveDialog::MultilevelList,
    ActiveDialog::Caption,
    ActiveDialog::TableOfFigures,
    ActiveDialog::CrossReference,
    ActiveDialog::MarkIndexEntry,
    ActiveDialog::MarkTocEntry,
    ActiveDialog::InsertIndex,
    ActiveDialog::ManageSources,
    ActiveDialog::InsertCitation,
    ActiveDialog::MasterDocument,
    ActiveDialog::MasterApplyTemplate,
    ActiveDialog::MultiOpenPrompt,
    ActiveDialog::ConvertToMasterPrompt,
    ActiveDialog::ConvertToMasterDocument,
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
    ActiveDialog::LanguagesOverview,
    ActiveDialog::Thesaurus,
    ActiveDialog::Hyphenation,
    ActiveDialog::Language,
    ActiveDialog::Print,
    ActiveDialog::About,
    ActiveDialog::RecoveryPrompt,
    ActiveDialog::UnsavedChangesPrompt,
    ActiveDialog::CompareDocuments,
    ActiveDialog::MergeDocuments,
    ActiveDialog::PrivacyInspector,
    ActiveDialog::ExportRedactedPdf,
    ActiveDialog::SaveNamedVersion,
    ActiveDialog::MarkdownSaveLossPrompt,
    ActiveDialog::OdtSaveLossPrompt,
    ActiveDialog::ExportLossPrompt,
    ActiveDialog::PasteSpecial,
    ActiveDialog::ProtectDocument,
    ActiveDialog::Settings,
    ActiveDialog::InsertSymbol,
    ActiveDialog::GoTo,
    ActiveDialog::DocumentProperties,
    ActiveDialog::BatchExport,
    ActiveDialog::ImportNotices,
    ActiveDialog::FontViewer,
    ActiveDialog::InsertTable,
    ActiveDialog::ColorPicker,
];

fn keystroke(key: &str, modifiers: Modifiers) -> Keystroke {
    Keystroke {
        key: key.to_owned(),
        key_char: None,
        modifiers,
    }
}

#[test]
fn zero_duplicate_mnemonics_across_all_dialogs_and_all_14_locales() {
    for locale in Locale::ALL {
        let cat = catalog(locale);
        for &dialog in ALL_DIALOGS {
            let replace_modes: &[bool] = if matches!(dialog, ActiveDialog::FindReplace { .. }) {
                &[false, true]
            } else {
                &[false]
            };
            for &replace in replace_modes {
                let dupes = collect_duplicate_mnemonics_in_locale(dialog, replace, cat);
                assert!(
                    dupes.is_empty(),
                    "duplicate mnemonics {dupes:?} in {dialog:?} (replace={replace}) for {locale:?}"
                );
                for entry in mnemonic_entries_for_dialog(dialog, replace) {
                    let raw = cat.translate(entry.label_key);
                    assert!(!raw.is_empty());
                    let (clean, inline, suffix) =
                        resolve_dialog_mnemonic_label(Some(entry.key), &raw);
                    assert!(!clean.is_empty());
                    assert!(inline.is_some() || suffix == Some(entry.key.to_ascii_uppercase()));
                }
            }
        }
    }
}

#[test]
fn alt_gr_and_shortcut_capture_bypass_never_fire_mnemonics_or_reveal() {
    let alt_only = Modifiers {
        alt: true,
        ..Modifiers::default()
    };
    let alt_gr = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::default()
    };
    assert!(next_alt_mnemonic_reveal(&alt_only, false));
    assert!(!next_alt_mnemonic_reveal(&alt_only, true));
    assert!(!next_alt_mnemonic_reveal(&alt_gr, false));

    assert_eq!(
        resolve_mnemonic_action(
            ActiveDialog::FindReplace { replace: true },
            true,
            &keystroke("n", alt_only),
            false,
            KeyPlatform::Windows
        ),
        Some(DialogMnemonicAction::FindNext)
    );
    assert_eq!(
        resolve_mnemonic_action(
            ActiveDialog::FindReplace { replace: true },
            true,
            &keystroke("q", alt_gr),
            false,
            KeyPlatform::Windows
        ),
        None
    );
    assert_eq!(
        resolve_mnemonic_action(
            ActiveDialog::Settings,
            false,
            &keystroke("a", alt_only),
            true,
            KeyPlatform::Windows
        ),
        None
    );
}

#[test]
fn ctrl_tab_cycles_forward_and_backward_across_all_tabbed_dialogs() {
    let ctrl_tab = keystroke(
        "tab",
        Modifiers {
            control: true,
            ..Modifiers::default()
        },
    );
    let ctrl_shift_tab = keystroke(
        "tab",
        Modifiers {
            control: true,
            shift: true,
            ..Modifiers::default()
        },
    );
    assert_eq!(is_dialog_ctrl_tab(&ctrl_tab, false), Some(false));
    assert_eq!(is_dialog_ctrl_tab(&ctrl_shift_tab, false), Some(true));
    assert_eq!(is_dialog_ctrl_tab(&ctrl_tab, true), None);

    assert_eq!(
        cycle_index_slice(
            &[FontDialogTab::Font, FontDialogTab::AdvancedTypography],
            FontDialogTab::Font,
            false
        ),
        FontDialogTab::AdvancedTypography
    );
    assert_eq!(
        cycle_index_slice(
            &[FontDialogTab::Font, FontDialogTab::AdvancedTypography],
            FontDialogTab::Font,
            true
        ),
        FontDialogTab::AdvancedTypography
    );

    assert_eq!(
        cycle_index_slice(
            &[
                ParagraphDialogTab::IndentsAndSpacing,
                ParagraphDialogTab::LineAndPageBreaks,
                ParagraphDialogTab::BordersAndFill,
                ParagraphDialogTab::Font,
                ParagraphDialogTab::Tabs,
                ParagraphDialogTab::Paddings,
            ],
            ParagraphDialogTab::Paddings,
            false
        ),
        ParagraphDialogTab::IndentsAndSpacing
    );
    assert_eq!(
        cycle_index_slice(
            &[
                ImageDialogTab::SizeAndWrap,
                ImageDialogTab::Crop,
                ImageDialogTab::Metadata
            ],
            ImageDialogTab::SizeAndWrap,
            true
        ),
        ImageDialogTab::Metadata
    );
    assert_eq!(
        cycle_index_slice(
            &[MediaOleTab::Ole, MediaOleTab::Media, MediaOleTab::Online],
            MediaOleTab::Media,
            false
        ),
        MediaOleTab::Online
    );

    // Skips disabled TablePosition when wrap_around is false, includes it when true.
    assert_eq!(
        cycle_table_properties_tab(TableAdvancedTab::BordersAndBackground, false, false),
        TableAdvancedTab::TextWrapping
    );
    assert_eq!(
        cycle_table_properties_tab(TableAdvancedTab::BordersAndBackground, true, false),
        TableAdvancedTab::TablePosition
    );

    let first_shape = InsertShapeSection::Category(ShapeTemplateCategory::Lines);
    assert_eq!(
        cycle_insert_shape_section(first_shape, true, true),
        InsertShapeSection::Recent
    );
}
