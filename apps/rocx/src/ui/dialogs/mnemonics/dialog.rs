use super::*;

#[must_use]
pub(in super::super) fn current_dialog_show_mnemonics() -> bool {
    RENDER_SHOW_MNEMONICS.with(Cell::get)
}

pub(in super::super) fn with_dialog_mnemonics_scope<R>(show: bool, f: impl FnOnce() -> R) -> R {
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
        | ActiveDialog::MailMerge
        | ActiveDialog::ZoteroCitation
        | ActiveDialog::ZoteroPrefs
        | ActiveDialog::ZoteroUnlinkConfirm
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

pub(super) fn dialog_underline_style() -> HighlightStyle {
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
pub(in super::super) fn render_dialog_mnemonic_label(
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
pub(in super::super) fn button_with_mnemonic(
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
pub(in super::super) const fn current_key_platform() -> KeyPlatform {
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
