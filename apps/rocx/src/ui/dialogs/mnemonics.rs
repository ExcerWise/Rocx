#![forbid(unsafe_code)]

//! Modal dialog keyboard mnemonics (`Alt+<letter>`) and `Ctrl+Tab` / `Ctrl+Shift+Tab` tab cycling.

use std::cell::Cell;
use std::collections::BTreeSet;

thread_local! {
    static RENDER_SHOW_MNEMONICS: Cell<bool> = const { Cell::new(false) };
}

#[must_use]
pub(super) fn current_dialog_show_mnemonics() -> bool {
    RENDER_SHOW_MNEMONICS.with(Cell::get)
}

pub(super) fn with_dialog_mnemonics_scope<R>(show: bool, f: impl FnOnce() -> R) -> R {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            RENDER_SHOW_MNEMONICS.with(|cell| cell.set(self.0));
        }
    }
    let prev = RENDER_SHOW_MNEMONICS.with(|cell| {
        let old = cell.get();
        cell.set(show);
        old
    });
    let _guard = Reset(prev);
    f()
}

use gpui_kit::base::LogicalStyledExt as _;
use gpui_kit::component::button::Button;
use gpui_kit::component::h_flex;
use gpui_kit::{
    AnyElement, App, Context, HighlightStyle, IntoElement as _, Keystroke, Modifiers,
    ParentElement as _, Styled as _, StyledText, UnderlineStyle, Window, div, px,
};
use rocx_commands::KeyPlatform;
use rocx_contracts::ShapeTemplateCategory;
use rocx_i18n::{Catalog, catalog};

use crate::state::ActiveDialog;
use crate::ui::AppWorkspaceView;
use crate::ui::keytips::{is_windows_alt_gr_modifiers, parse_mnemonic};

use super::find_replace::{record_find_replace_history, sync_find_dialog_hit_in_workspace};
use super::formatting_dialogs::{
    BookmarkDialogState, FontDialogTab, ImageDialogTab, InsertShapeSection, MediaOleTab,
    ParagraphDialogTab, TableAdvancedTab, run_manage_sources_action, sync_manage_sources_inputs,
};
use super::privacy_dialogs::execute_redact_command;
use super::proofing_templates::sync_spelling_replacement_input;
use super::shell_dialogs::{GoToTargetKind, SettingsTab, run_go_to_step};
use super::{
    apply_and_close_dialog, apply_dialog_commands, close_active_modal, confirm_and_close_dialog,
    run_on_workspace_window,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogMnemonicAction {
    OpenHelp,
    Confirm,
    Cancel,
    FocusInput(&'static str),
    FindNext,
    ReplaceOne,
    ReplaceAll,
    GoToNext,
    GoToPrevious,
    SpellingIgnoreOnce,
    SpellingIgnoreAll,
    SpellingAddToDict,
    SpellingChange,
    SaveLossDocx,
    SaveLossConfirm,
    UnsavedSave,
    UnsavedDontSave,
    BookmarkAdd,
    BookmarkDelete,
    ManageSourcesSave,
    ManageSourcesNew,
    ManageSourcesDelete,
    MarkIndexMark,
    MarkIndexMarkAll,
    RedactionFindMark,
    RedactionMarkSelection,
    RedactionExportPdf,
    FontToggleBold,
    FontToggleItalic,
    FontToggleUnderline,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DialogMnemonicEntry {
    pub key: char,
    pub label_key: &'static str,
    pub action: DialogMnemonicAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DialogFooterKind {
    OkCancel,
    CloseOnly,
    Custom,
}

#[must_use]
pub const fn dialog_footer_kind(dialog: ActiveDialog) -> DialogFooterKind {
    match dialog {
        ActiveDialog::None => DialogFooterKind::CloseOnly,
        ActiveDialog::Print
        | ActiveDialog::FindReplace { .. }
        | ActiveDialog::GoTo
        | ActiveDialog::Spelling
        | ActiveDialog::UnsavedChangesPrompt
        | ActiveDialog::MarkdownSaveLossPrompt
        | ActiveDialog::OdtSaveLossPrompt
        | ActiveDialog::ExportLossPrompt
        | ActiveDialog::Bookmark
        | ActiveDialog::ManageStyles
        | ActiveDialog::ManageSources
        | ActiveDialog::MarkIndexEntry
        | ActiveDialog::MasterDocument
        | ActiveDialog::MasterApplyTemplate
        | ActiveDialog::ConvertToMasterPrompt
        | ActiveDialog::ConvertToMasterDocument
        | ActiveDialog::MultiOpenPrompt
        | ActiveDialog::PrivacyInspector
        | ActiveDialog::Redaction
        | ActiveDialog::Compliance
        | ActiveDialog::ComplianceCorrect
        | ActiveDialog::LanguagesOverview
        | ActiveDialog::UpdateCheck
        | ActiveDialog::RecoveryPrompt => DialogFooterKind::Custom,
        ActiveDialog::About
        | ActiveDialog::WordCount
        | ActiveDialog::ImportNotices
        | ActiveDialog::FontViewer => DialogFooterKind::CloseOnly,
        _ => DialogFooterKind::OkCancel,
    }
}

/// Returns active mnemonic bindings for `(dialog, replace_mode)` excluding duplicate letters.
#[must_use]
pub fn mnemonic_entries_for_dialog(
    dialog: ActiveDialog,
    replace_mode: bool,
) -> Vec<DialogMnemonicEntry> {
    let mut entries = Vec::new();
    if crate::ui::help::dialog_help_url(dialog, rocx_i18n::Locale::En).is_some() {
        entries.push(DialogMnemonicEntry {
            key: 'H',
            label_key: "help.dialogButton",
            action: DialogMnemonicAction::OpenHelp,
        });
    }
    match dialog {
        ActiveDialog::FindReplace { .. } => {
            entries.extend([
                DialogMnemonicEntry {
                    key: 'F',
                    label_key: "findReplace.findWhat",
                    action: DialogMnemonicAction::FocusInput("find.query"),
                },
                DialogMnemonicEntry {
                    key: 'N',
                    label_key: "findReplace.findNext",
                    action: DialogMnemonicAction::FindNext,
                },
                DialogMnemonicEntry {
                    key: 'C',
                    label_key: "common.close",
                    action: DialogMnemonicAction::Cancel,
                },
            ]);
            if replace_mode {
                entries.extend([
                    DialogMnemonicEntry {
                        key: 'P',
                        label_key: "findReplace.replaceWith",
                        action: DialogMnemonicAction::FocusInput("find.replace"),
                    },
                    DialogMnemonicEntry {
                        key: 'R',
                        label_key: "findReplace.replace",
                        action: DialogMnemonicAction::ReplaceOne,
                    },
                    DialogMnemonicEntry {
                        key: 'L',
                        label_key: "findReplace.replaceAll",
                        action: DialogMnemonicAction::ReplaceAll,
                    },
                ]);
            }
        }
        ActiveDialog::GoTo => entries.extend([
            DialogMnemonicEntry {
                key: 'G',
                label_key: "dialogs.goTo.dialogTitle",
                action: DialogMnemonicAction::Confirm,
            },
            DialogMnemonicEntry {
                key: 'N',
                label_key: "dialogs.goTo.next",
                action: DialogMnemonicAction::GoToNext,
            },
            DialogMnemonicEntry {
                key: 'P',
                label_key: "dialogs.goTo.previous",
                action: DialogMnemonicAction::GoToPrevious,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.close",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::Spelling => entries.extend([
            DialogMnemonicEntry {
                key: 'R',
                label_key: "proofing.change",
                action: DialogMnemonicAction::SpellingChange,
            },
            DialogMnemonicEntry {
                key: 'I',
                label_key: "proofing.ignoreOnce",
                action: DialogMnemonicAction::SpellingIgnoreOnce,
            },
            DialogMnemonicEntry {
                key: 'G',
                label_key: "proofing.ignoreAll",
                action: DialogMnemonicAction::SpellingIgnoreAll,
            },
            DialogMnemonicEntry {
                key: 'A',
                label_key: "proofing.addToDictionary",
                action: DialogMnemonicAction::SpellingAddToDict,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.close",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::UnsavedChangesPrompt => entries.extend([
            DialogMnemonicEntry {
                key: 'S',
                label_key: "savePrompt.save",
                action: DialogMnemonicAction::UnsavedSave,
            },
            DialogMnemonicEntry {
                key: 'D',
                label_key: "savePrompt.dontSave",
                action: DialogMnemonicAction::UnsavedDontSave,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.cancel",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::MarkdownSaveLossPrompt => entries.extend([
            DialogMnemonicEntry {
                key: 'S',
                label_key: "markdownSave.saveAsDocx",
                action: DialogMnemonicAction::SaveLossDocx,
            },
            DialogMnemonicEntry {
                key: 'E',
                label_key: "markdownSave.saveAsMarkdown",
                action: DialogMnemonicAction::SaveLossConfirm,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.cancel",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::OdtSaveLossPrompt => entries.extend([
            DialogMnemonicEntry {
                key: 'S',
                label_key: "odtSave.saveAsDocx",
                action: DialogMnemonicAction::SaveLossDocx,
            },
            DialogMnemonicEntry {
                key: 'E',
                label_key: "odtSave.saveAsOdt",
                action: DialogMnemonicAction::SaveLossConfirm,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.cancel",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::ExportLossPrompt => entries.extend([
            DialogMnemonicEntry {
                key: 'S',
                label_key: "exportLoss.saveAsDocx",
                action: DialogMnemonicAction::SaveLossDocx,
            },
            DialogMnemonicEntry {
                key: 'E',
                label_key: "exportLoss.continueExport",
                action: DialogMnemonicAction::SaveLossConfirm,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.cancel",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::Font => entries.extend([
            DialogMnemonicEntry {
                key: 'F',
                label_key: "dialogs.font.fontLabel",
                action: DialogMnemonicAction::FocusInput("font.family"),
            },
            DialogMnemonicEntry {
                key: 'S',
                label_key: "dialogs.font.sizeLabel",
                action: DialogMnemonicAction::FocusInput("font.size"),
            },
            DialogMnemonicEntry {
                key: 'B',
                label_key: "formattingBar.bold",
                action: DialogMnemonicAction::FontToggleBold,
            },
            DialogMnemonicEntry {
                key: 'I',
                label_key: "formattingBar.italic",
                action: DialogMnemonicAction::FontToggleItalic,
            },
            DialogMnemonicEntry {
                key: 'U',
                label_key: "formattingBar.underline",
                action: DialogMnemonicAction::FontToggleUnderline,
            },
            DialogMnemonicEntry {
                key: 'A',
                label_key: "common.apply",
                action: DialogMnemonicAction::Confirm,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.cancel",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::Print => entries.extend([
            DialogMnemonicEntry {
                key: 'P',
                label_key: "print.submitPrint",
                action: DialogMnemonicAction::Confirm,
            },
            DialogMnemonicEntry {
                key: 'O',
                label_key: "print.copies",
                action: DialogMnemonicAction::FocusInput("print.copies"),
            },
            DialogMnemonicEntry {
                key: 'R',
                label_key: "print.pageRange",
                action: DialogMnemonicAction::FocusInput("print.range"),
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.cancel",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::Bookmark => entries.extend([
            DialogMnemonicEntry {
                key: 'N',
                label_key: "dialogs.bookmark.name",
                action: DialogMnemonicAction::FocusInput("bookmark.name"),
            },
            DialogMnemonicEntry {
                key: 'A',
                label_key: "dialogs.bookmark.add",
                action: DialogMnemonicAction::BookmarkAdd,
            },
            DialogMnemonicEntry {
                key: 'D',
                label_key: "dialogs.bookmark.delete",
                action: DialogMnemonicAction::BookmarkDelete,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.close",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::ManageStyles => entries.extend([
            DialogMnemonicEntry {
                key: 'N',
                label_key: "stylesDialog.newName",
                action: DialogMnemonicAction::FocusInput("style.rename"),
            },
            DialogMnemonicEntry {
                key: 'R',
                label_key: "stylesDialog.renameStyle",
                action: DialogMnemonicAction::Confirm,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.close",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::ManageSources => entries.extend([
            DialogMnemonicEntry {
                key: 'S',
                label_key: "dialogs.manageSources.saveSource",
                action: DialogMnemonicAction::ManageSourcesSave,
            },
            DialogMnemonicEntry {
                key: 'N',
                label_key: "dialogs.manageSources.newSource",
                action: DialogMnemonicAction::ManageSourcesNew,
            },
            DialogMnemonicEntry {
                key: 'D',
                label_key: "dialogs.manageSources.delete",
                action: DialogMnemonicAction::ManageSourcesDelete,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.close",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::MarkIndexEntry => entries.extend([
            DialogMnemonicEntry {
                key: 'E',
                label_key: "dialogs.markIndexEntry.mainEntry",
                action: DialogMnemonicAction::FocusInput("mark_index.main"),
            },
            DialogMnemonicEntry {
                key: 'M',
                label_key: "dialogs.markIndexEntry.mark",
                action: DialogMnemonicAction::MarkIndexMark,
            },
            DialogMnemonicEntry {
                key: 'L',
                label_key: "dialogs.markIndexEntry.markAll",
                action: DialogMnemonicAction::MarkIndexMarkAll,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.close",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::PrivacyInspector => entries.extend([
            DialogMnemonicEntry {
                key: 'R',
                label_key: "dialogs.privacy.scrubAction",
                action: DialogMnemonicAction::Confirm,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.close",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::MasterApplyTemplate => entries.extend([
            DialogMnemonicEntry {
                key: 'A',
                label_key: "dialogs.masterTemplate.applyButton",
                action: DialogMnemonicAction::Confirm,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.cancel",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::Redaction => entries.extend([
            DialogMnemonicEntry {
                key: 'Q',
                label_key: "findReplace.findWhat",
                action: DialogMnemonicAction::FocusInput("redact.search"),
            },
            DialogMnemonicEntry {
                key: 'F',
                label_key: "findReplace.findTab",
                action: DialogMnemonicAction::RedactionFindMark,
            },
            DialogMnemonicEntry {
                key: 'M',
                label_key: "dialogs.redaction.markSelection",
                action: DialogMnemonicAction::RedactionMarkSelection,
            },
            DialogMnemonicEntry {
                key: 'E',
                label_key: "dialogs.redaction.applyAndExport",
                action: DialogMnemonicAction::RedactionExportPdf,
            },
            DialogMnemonicEntry {
                key: 'C',
                label_key: "common.close",
                action: DialogMnemonicAction::Cancel,
            },
        ]),
        ActiveDialog::None => {}
        _ => match dialog_footer_kind(dialog) {
            DialogFooterKind::OkCancel => entries.extend([
                DialogMnemonicEntry {
                    key: 'A',
                    label_key: "common.apply",
                    action: DialogMnemonicAction::Confirm,
                },
                DialogMnemonicEntry {
                    key: 'C',
                    label_key: "common.cancel",
                    action: DialogMnemonicAction::Cancel,
                },
            ]),
            DialogFooterKind::CloseOnly | DialogFooterKind::Custom => {
                entries.push(DialogMnemonicEntry {
                    key: 'C',
                    label_key: "common.close",
                    action: DialogMnemonicAction::Cancel,
                });
            }
        },
    }
    entries
}

/// Resolves `(display_text, inline_underline_bytes, non_latin_suffix)` for a dialog control label.
#[must_use]
pub fn resolve_dialog_mnemonic_label(
    target: Option<char>,
    localized_label: &str,
) -> (String, Option<(usize, usize)>, Option<char>) {
    let (clean, parsed) = parse_mnemonic(localized_label);
    if let Some((byte_idx, _)) = parsed
        && let Some(ch) = clean.get(byte_idx..).and_then(|s| s.chars().next())
    {
        return (clean, Some((byte_idx, byte_idx + ch.len_utf8())), None);
    }
    let Some(target) = target.map(|c| c.to_ascii_uppercase()) else {
        return (clean, None, None);
    };
    if let Some((byte_idx, ch)) = clean
        .char_indices()
        .find(|(_, c)| c.to_ascii_uppercase() == target)
    {
        return (clean, Some((byte_idx, byte_idx + ch.len_utf8())), None);
    }
    (clean, None, Some(target))
}

fn dialog_underline_style() -> HighlightStyle {
    HighlightStyle {
        underline: Some(UnderlineStyle {
            thickness: px(1.0),
            color: None,
            wavy: false,
        }),
        ..Default::default()
    }
}

/// Renders a dialog control label, underlining its mnemonic letter only when `show_mnemonics` is true.
#[must_use]
pub(super) fn render_dialog_mnemonic_label(
    target: Option<char>,
    localized_label: &str,
    show_mnemonics: bool,
    cx: &App,
) -> AnyElement {
    let (clean, inline_range, suffix_char) = resolve_dialog_mnemonic_label(target, localized_label);
    if !show_mnemonics {
        return div().child(StyledText::new(clean)).into_any_element();
    }
    if let Some((start, end)) = inline_range {
        let range = start..end;
        let styled = if range.is_empty() {
            StyledText::new(clean)
        } else {
            StyledText::new(clean).with_highlights([(range, dialog_underline_style())])
        };
        return div().child(styled).into_any_element();
    }
    if let Some(ch) = suffix_char {
        let badge = format!("({ch})");
        let range = 1..(1 + ch.len_utf8());
        return h_flex()
            .flex_row_dir(cx)
            .items_center()
            .gap_1()
            .child(StyledText::new(clean))
            .child(StyledText::new(badge).with_highlights([(range, dialog_underline_style())]))
            .into_any_element();
    }
    div().child(StyledText::new(clean)).into_any_element()
}

/// Builds a `Button` whose accessible label is preserved while displaying underlined mnemonic text when active.
#[must_use]
pub(super) fn button_with_mnemonic(
    id: impl Into<gpui_kit::ElementId>,
    target: Option<char>,
    localized_label: &str,
    show_mnemonics: bool,
    cx: &App,
) -> Button {
    let (clean, _, _) = resolve_dialog_mnemonic_label(target, localized_label);
    Button::new(id)
        .accessibility_label(clean)
        .child(render_dialog_mnemonic_label(
            target,
            localized_label,
            show_mnemonics,
            cx,
        ))
}

#[must_use]
pub(super) const fn current_key_platform() -> KeyPlatform {
    #[cfg(target_os = "macos")]
    {
        KeyPlatform::MacOs
    }
    #[cfg(not(target_os = "macos"))]
    {
        KeyPlatform::Windows
    }
}

#[must_use]
pub fn next_alt_mnemonic_reveal(modifiers: &Modifiers, bypassed: bool) -> bool {
    !bypassed
        && modifiers.alt
        && !modifiers.control
        && !modifiers.platform
        && !modifiers.function
        && !is_windows_alt_gr_modifiers(modifiers, current_key_platform())
}

#[must_use]
pub fn resolve_mnemonic_action(
    dialog: ActiveDialog,
    replace_mode: bool,
    ks: &Keystroke,
    bypassed: bool,
    platform: KeyPlatform,
) -> Option<DialogMnemonicAction> {
    if bypassed
        || !ks.modifiers.alt
        || ks.modifiers.control
        || ks.modifiers.platform
        || ks.modifiers.function
        || is_windows_alt_gr_modifiers(&ks.modifiers, platform)
    {
        return None;
    }
    let mut chars = ks.key.chars();
    let ch = chars.next()?;
    if chars.next().is_some() || !ch.is_ascii_alphabetic() {
        return None;
    }
    let target = ch.to_ascii_uppercase();
    mnemonic_entries_for_dialog(dialog, replace_mode)
        .into_iter()
        .find(|entry| entry.key == target)
        .map(|entry| entry.action)
}

#[must_use]
pub fn is_dialog_ctrl_tab(ks: &Keystroke, bypassed: bool) -> Option<bool> {
    if bypassed
        || !ks.modifiers.control
        || ks.modifiers.alt
        || ks.modifiers.platform
        || !ks.key.eq_ignore_ascii_case("tab")
    {
        return None;
    }
    Some(ks.modifiers.shift)
}

/// Computes next index wrapping forward (`reverse == false`) or backward (`reverse == true`).
#[must_use]
pub const fn next_tab_index(len: usize, current: usize, reverse: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if reverse {
        if current == 0 { len - 1 } else { current - 1 }
    } else {
        (current + 1) % len
    }
}

/// Cycles over any fixed slice of tab variants, wrapping cleanly at both ends.
#[must_use]
pub fn cycle_index_slice<T: Copy + PartialEq>(items: &[T], current: T, reverse: bool) -> T {
    if items.is_empty() {
        return current;
    }
    let cur_idx = items.iter().position(|&item| item == current).unwrap_or(0);
    items[next_tab_index(items.len(), cur_idx, reverse)]
}

#[must_use]
pub fn cycle_table_properties_tab(
    current: TableAdvancedTab,
    wrap_around: bool,
    reverse: bool,
) -> TableAdvancedTab {
    const WITH_WRAP: &[TableAdvancedTab] = &[
        TableAdvancedTab::Table,
        TableAdvancedTab::Row,
        TableAdvancedTab::Column,
        TableAdvancedTab::Cell,
        TableAdvancedTab::BordersAndBackground,
        TableAdvancedTab::TablePosition,
        TableAdvancedTab::TextWrapping,
        TableAdvancedTab::AlternativeText,
    ];
    const WITHOUT_WRAP: &[TableAdvancedTab] = &[
        TableAdvancedTab::Table,
        TableAdvancedTab::Row,
        TableAdvancedTab::Column,
        TableAdvancedTab::Cell,
        TableAdvancedTab::BordersAndBackground,
        TableAdvancedTab::TextWrapping,
        TableAdvancedTab::AlternativeText,
    ];
    let tabs = if wrap_around { WITH_WRAP } else { WITHOUT_WRAP };
    cycle_index_slice(tabs, current, reverse)
}

#[must_use]
pub fn cycle_insert_shape_section(
    current: InsertShapeSection,
    has_recent: bool,
    reverse: bool,
) -> InsertShapeSection {
    let mut sections = Vec::with_capacity(ShapeTemplateCategory::ALL.len() + 1);
    if has_recent {
        sections.push(InsertShapeSection::Recent);
    }
    for cat in ShapeTemplateCategory::ALL {
        sections.push(InsertShapeSection::Category(cat));
    }
    cycle_index_slice(&sections, current, reverse)
}

pub(super) fn handle_dialog_ctrl_tab(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    reverse: bool,
    cx: &mut Context<AppWorkspaceView>,
) -> bool {
    const FONT_TABS: &[FontDialogTab] = &[FontDialogTab::Font, FontDialogTab::AdvancedTypography];
    const PARA_TABS: &[ParagraphDialogTab] = &[
        ParagraphDialogTab::IndentsAndSpacing,
        ParagraphDialogTab::LineAndPageBreaks,
        ParagraphDialogTab::BordersAndFill,
        ParagraphDialogTab::Font,
        ParagraphDialogTab::Tabs,
        ParagraphDialogTab::Paddings,
    ];
    const IMG_TABS: &[ImageDialogTab] = &[
        ImageDialogTab::SizeAndWrap,
        ImageDialogTab::Crop,
        ImageDialogTab::Metadata,
    ];
    const MEDIA_TABS: &[MediaOleTab] = &[MediaOleTab::Ole, MediaOleTab::Media, MediaOleTab::Online];

    let changed = match dialog {
        ActiveDialog::Font => {
            ws.dialog_host.font.active_tab =
                cycle_index_slice(FONT_TABS, ws.dialog_host.font.active_tab, reverse);
            true
        }
        ActiveDialog::Paragraph | ActiveDialog::Tabs => {
            ws.dialog_host.paragraph.active_tab =
                cycle_index_slice(PARA_TABS, ws.dialog_host.paragraph.active_tab, reverse);
            true
        }
        ActiveDialog::TableProperties if ws.dialog_host.table_props.has_table => {
            ws.dialog_host.table_props.active_tab = cycle_table_properties_tab(
                ws.dialog_host.table_props.active_tab,
                ws.dialog_host.table_props.wrap_around,
                reverse,
            );
            true
        }
        ActiveDialog::ImageProperties | ActiveDialog::ImageCrop | ActiveDialog::ImageResize => {
            ws.dialog_host.image.tab =
                cycle_index_slice(IMG_TABS, ws.dialog_host.image.tab, reverse);
            true
        }
        ActiveDialog::InsertMediaOle => {
            ws.dialog_host.media_ole.active_tab =
                cycle_index_slice(MEDIA_TABS, ws.dialog_host.media_ole.active_tab, reverse);
            true
        }
        ActiveDialog::FindReplace { .. } => {
            ws.dialog_host.find_replace.replace_mode = !ws.dialog_host.find_replace.replace_mode;
            true
        }
        ActiveDialog::GoTo => {
            ws.dialog_host.go_to.target_kind = cycle_index_slice(
                &GoToTargetKind::ALL,
                ws.dialog_host.go_to.target_kind,
                reverse,
            );
            ws.dialog_host.go_to.validation_error = None;
            true
        }
        ActiveDialog::Settings => {
            ws.dialog_host.settings.tab =
                cycle_index_slice(&SettingsTab::ALL, ws.dialog_host.settings.tab, reverse);
            ws.dialog_host.settings.capturing_shortcut = false;
            ws.dialog_host.settings.pending_conflict = None;
            ws.dialog_host.settings.validation_error = None;
            true
        }
        ActiveDialog::InsertShape => {
            let has_recent = !ws.state.settings.recent_shapes.is_empty();
            ws.dialog_host.insert_shape.active_section = cycle_insert_shape_section(
                ws.dialog_host.insert_shape.active_section,
                has_recent,
                reverse,
            );
            true
        }
        _ => false,
    };
    if changed {
        cx.notify();
    }
    changed
}

pub(super) fn dispatch_dialog_mnemonic(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    action: DialogMnemonicAction,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let locale = ws.state.session.locale();
    let cat = catalog(locale);
    match action {
        DialogMnemonicAction::OpenHelp => {
            if let Some(url) = crate::ui::help::dialog_help_url(dialog, locale) {
                cx.open_url(&url);
            }
        }
        DialogMnemonicAction::Confirm => {
            confirm_and_close_dialog(ws, dialog, window, cx);
        }
        DialogMnemonicAction::Cancel => {
            if dialog == ActiveDialog::ColorPicker {
                super::color_picker::cancel_color_picker_dialog(ws, window, cx);
            } else {
                super::cancel_pending_prompt_state_for_dialog(ws, dialog, cx);
                close_active_modal(ws, window, cx);
            }
        }
        DialogMnemonicAction::FocusInput(key) => {
            if let Some(input) = ws.dialog_host.inputs.get(key).cloned() {
                input.update(cx, |state, input_cx| state.focus(window, input_cx));
            }
        }
        DialogMnemonicAction::FindNext
        | DialogMnemonicAction::ReplaceOne
        | DialogMnemonicAction::ReplaceAll => dispatch_find_replace_mnemonic(ws, action, cat, cx),
        DialogMnemonicAction::GoToNext => run_go_to_step(ws, true, window, cx),
        DialogMnemonicAction::GoToPrevious => run_go_to_step(ws, false, window, cx),
        DialogMnemonicAction::SpellingChange
        | DialogMnemonicAction::SpellingIgnoreOnce
        | DialogMnemonicAction::SpellingIgnoreAll
        | DialogMnemonicAction::SpellingAddToDict => {
            dispatch_spelling_mnemonic(ws, action, window, cx);
        }
        DialogMnemonicAction::SaveLossDocx | DialogMnemonicAction::SaveLossConfirm => {
            dispatch_save_loss_mnemonic(ws, dialog, action, window, cx);
        }
        DialogMnemonicAction::UnsavedSave => {
            close_active_modal(ws, window, cx);
            run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
                view.resolve_unsaved_save(ws_win, ws_cx);
            });
        }
        DialogMnemonicAction::UnsavedDontSave => {
            close_active_modal(ws, window, cx);
            run_on_workspace_window(ws, cx, |view, ws_win, ws_cx| {
                view.resolve_unsaved_discard(ws_win, ws_cx);
            });
        }
        DialogMnemonicAction::BookmarkAdd => match ws.dialog_host.bookmark.add_command(cat) {
            Ok(cmd) => apply_and_close_dialog(ws, &[cmd], window, cx),
            Err(err) => {
                ws.dialog_host.bookmark.validation_error = Some(err);
                cx.notify();
            }
        },
        DialogMnemonicAction::BookmarkDelete => {
            if let Some(cmd) = ws.dialog_host.bookmark.delete_command() {
                if let Err(err) = apply_dialog_commands(ws, &[cmd], window, cx) {
                    ws.dialog_host.bookmark.validation_error = Some(err);
                } else {
                    ws.dialog_host.bookmark = BookmarkDialogState::from_session(&ws.state.session);
                    let next_name = ws.dialog_host.bookmark.name.clone();
                    ws.dialog_host
                        .set_input_text("bookmark.name", &next_name, window, cx);
                }
                cx.notify();
            }
        }
        DialogMnemonicAction::ManageSourcesSave => {
            match ws.dialog_host.manage_sources.upsert_command(cat) {
                Ok(cmd) => {
                    let next_tag = ws.dialog_host.manage_sources.tag.trim().to_owned();
                    run_manage_sources_action(ws, cmd, Some(next_tag), window, cx);
                }
                Err(err) => {
                    ws.dialog_host.manage_sources.validation_error = Some(err);
                    cx.notify();
                }
            }
        }
        DialogMnemonicAction::ManageSourcesNew => {
            ws.dialog_host.manage_sources.clear_form_for_new();
            sync_manage_sources_inputs(ws, window, cx);
            cx.notify();
        }
        DialogMnemonicAction::ManageSourcesDelete => {
            if let Some(cmd) = ws.dialog_host.manage_sources.delete_selected_command() {
                run_manage_sources_action(ws, cmd, None, window, cx);
            }
        }
        DialogMnemonicAction::MarkIndexMark | DialogMnemonicAction::MarkIndexMarkAll => {
            let mark_all = matches!(action, DialogMnemonicAction::MarkIndexMarkAll);
            match ws.dialog_host.mark_index_entry.to_command(mark_all, cat) {
                Ok(cmd) => apply_and_close_dialog(ws, &[cmd], window, cx),
                Err(err) => {
                    ws.dialog_host.mark_index_entry.validation_error = Some(err);
                    cx.notify();
                }
            }
        }
        DialogMnemonicAction::RedactionFindMark => {
            let cmd = ws.dialog_host.redaction.build_find_and_mark_command(cat);
            execute_redact_command(ws, cmd, None, cx);
        }
        DialogMnemonicAction::RedactionMarkSelection => {
            let cmd = ws.dialog_host.redaction.build_mark_selection_command();
            execute_redact_command(ws, cmd, None, cx);
        }
        DialogMnemonicAction::RedactionExportPdf => {
            ws.open_native_redacted_pdf_dialog(window, cx);
        }
        DialogMnemonicAction::FontToggleBold => {
            ws.dialog_host.font.bold = !ws.dialog_host.font.bold;
            cx.notify();
        }
        DialogMnemonicAction::FontToggleItalic => {
            ws.dialog_host.font.italic = !ws.dialog_host.font.italic;
            cx.notify();
        }
        DialogMnemonicAction::FontToggleUnderline => {
            ws.dialog_host.font.underline = if ws.dialog_host.font.underline == "single" {
                "none".to_owned()
            } else {
                "single".to_owned()
            };
            cx.notify();
        }
    }
}

fn dispatch_find_replace_mnemonic(
    ws: &mut AppWorkspaceView,
    action: DialogMnemonicAction,
    cat: &Catalog,
    cx: &mut Context<AppWorkspaceView>,
) {
    match action {
        DialogMnemonicAction::FindNext => {
            record_find_replace_history(ws, false);
            match ws
                .dialog_host
                .find_replace
                .step_match(&mut ws.state.session, true, cat)
            {
                Ok(()) => sync_find_dialog_hit_in_workspace(ws, cx),
                Err(err) => ws.dialog_host.find_replace.error_message = Some(err),
            }
        }
        DialogMnemonicAction::ReplaceOne => {
            record_find_replace_history(ws, true);
            match ws
                .dialog_host
                .find_replace
                .execute_replace(&mut ws.state.session, cat)
            {
                Ok(true) => {
                    ws.invalidate_document_caches();
                    sync_find_dialog_hit_in_workspace(ws, cx);
                }
                Ok(false) => {}
                Err(err) => ws.dialog_host.find_replace.error_message = Some(err),
            }
        }
        DialogMnemonicAction::ReplaceAll => {
            record_find_replace_history(ws, true);
            match ws
                .dialog_host
                .find_replace
                .execute_replace_all(&mut ws.state.session, cat)
            {
                Ok(n) if n > 0 => ws.invalidate_document_caches(),
                Ok(_) => {}
                Err(err) => ws.dialog_host.find_replace.error_message = Some(err),
            }
        }
        _ => {}
    }
    cx.notify();
}

fn dispatch_spelling_mnemonic(
    ws: &mut AppWorkspaceView,
    action: DialogMnemonicAction,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    let locale = ws.state.session.locale();
    let cat = catalog(locale);
    match action {
        DialogMnemonicAction::SpellingChange => {
            if let Err(err) = ws
                .dialog_host
                .spelling
                .change_current(&mut ws.state.session)
            {
                ws.dialog_host.spelling.error_message = Some(err);
            } else {
                sync_spelling_replacement_input(ws, window, cx);
            }
        }
        DialogMnemonicAction::SpellingIgnoreOnce => {
            ws.dialog_host.spelling.ignore_once();
            let next = ws.dialog_host.spelling.replacement_text.clone();
            ws.dialog_host
                .set_input_text("proof.replacement", &next, window, cx);
        }
        DialogMnemonicAction::SpellingIgnoreAll => {
            if let Err(err) = ws
                .dialog_host
                .spelling
                .ignore_current(&mut ws.state.session)
            {
                ws.dialog_host.spelling.error_message = Some(err);
            } else {
                sync_spelling_replacement_input(ws, window, cx);
            }
        }
        DialogMnemonicAction::SpellingAddToDict => {
            let profile = ws.state.profile.clone();
            if let Err(err) = ws.dialog_host.spelling.add_current_to_dictionary(
                &profile,
                &mut ws.state.session,
                cat,
            ) {
                ws.dialog_host.spelling.error_message = Some(err);
            } else {
                sync_spelling_replacement_input(ws, window, cx);
            }
        }
        _ => {}
    }
    cx.notify();
}

fn dispatch_save_loss_mnemonic(
    ws: &mut AppWorkspaceView,
    dialog: ActiveDialog,
    action: DialogMnemonicAction,
    window: &mut Window,
    cx: &mut Context<AppWorkspaceView>,
) {
    close_active_modal(ws, window, cx);
    run_on_workspace_window(ws, cx, move |view, ws_win, ws_cx| match (dialog, action) {
        (ActiveDialog::MarkdownSaveLossPrompt, DialogMnemonicAction::SaveLossDocx) => {
            view.redirect_pending_markdown_save_to_docx(ws_win, ws_cx);
        }
        (ActiveDialog::MarkdownSaveLossPrompt, DialogMnemonicAction::SaveLossConfirm) => {
            view.confirm_pending_markdown_save(ws_win, ws_cx);
        }
        (ActiveDialog::OdtSaveLossPrompt, DialogMnemonicAction::SaveLossDocx) => {
            view.redirect_pending_odt_save_to_docx(ws_win, ws_cx);
        }
        (ActiveDialog::OdtSaveLossPrompt, DialogMnemonicAction::SaveLossConfirm) => {
            view.confirm_pending_odt_save(ws_win, ws_cx);
        }
        (ActiveDialog::ExportLossPrompt, DialogMnemonicAction::SaveLossDocx) => {
            view.redirect_pending_export_loss_to_docx(ws_win, ws_cx);
        }
        (ActiveDialog::ExportLossPrompt, DialogMnemonicAction::SaveLossConfirm) => {
            view.confirm_pending_export_loss(ws_win, ws_cx);
        }
        _ => {}
    });
}

/// Checks whether a dialog key set across a slice of `(dialog, replace_mode)` has unique uppercase letters.
#[must_use]
pub fn collect_duplicate_mnemonics_in_locale(
    dialog: ActiveDialog,
    replace_mode: bool,
    cat: &Catalog,
) -> Vec<char> {
    let mut seen = BTreeSet::new();
    let mut dupes = Vec::new();
    for entry in mnemonic_entries_for_dialog(dialog, replace_mode) {
        let _translated = cat.translate(entry.label_key);
        let key = entry.key.to_ascii_uppercase();
        if !seen.insert(key) {
            dupes.push(key);
        }
    }
    dupes
}

#[cfg(test)]
mod tests {
    use gpui_kit::{Keystroke, Modifiers};
    use rocx_commands::KeyPlatform;
    use rocx_contracts::ShapeTemplateCategory;
    use rocx_i18n::{Locale, catalog};

    use crate::state::ActiveDialog;

    use super::{
        DialogMnemonicAction, FontDialogTab, ImageDialogTab, InsertShapeSection, MediaOleTab,
        ParagraphDialogTab, TableAdvancedTab, collect_duplicate_mnemonics_in_locale,
        cycle_index_slice, cycle_insert_shape_section, cycle_table_properties_tab,
        is_dialog_ctrl_tab, mnemonic_entries_for_dialog, next_alt_mnemonic_reveal,
        resolve_dialog_mnemonic_label, resolve_mnemonic_action,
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
        ActiveDialog::Redaction,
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
}
