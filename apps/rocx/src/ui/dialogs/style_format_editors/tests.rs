use rocx_commands::{
    CustomKeymap, EditorSession, KeyCode, KeyModifiers, KeyPlatform, SessionConfig,
    ShortcutKeyChord,
};
use rocx_i18n::{Locale, catalog};
use rocx_store::{OoxmlProperty, StyleDefinition, StyleKind};

use super::{
    StyleBorderEdgeDraft, StyleBorderPreset, StyleFormatDraft, StyleNumberingMode,
    StyleRunPropInput, StyleSubEditor,
};

#[test]
fn dialog_literal_labels_resolve_in_every_locale() {
    let mut dirs = vec![std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/dialogs")];
    let mut keys = std::collections::BTreeSet::new();
    while let Some(dir) = dirs.pop() {
        for item in std::fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                let source = std::fs::read_to_string(path).unwrap();
                for marker in [concat!(".translate", "("), concat!(".format", "(")] {
                    for suffix in source.split(marker).skip(1) {
                        if let Some(literal) = suffix.trim_start().strip_prefix('"')
                            && let Some((key, _)) = literal.split_once('"')
                        {
                            keys.insert(key.to_owned());
                        }
                    }
                }
            }
        }
    }
    assert!(keys.contains("dialogs.paragraph.ok"));
    for locale in Locale::ALL {
        let cat = catalog(locale);
        for key in &keys {
            assert!(
                cat.get(key).is_some_and(|v| !v.is_empty()),
                "{locale:?}: {key}"
            );
        }
    }
}

#[test]
fn format_menu_has_word_eight_items_without_text_effects_and_gates_character_styles() {
    assert_eq!(StyleSubEditor::ALL.len(), 8);
    assert!(!StyleSubEditor::Font.is_paragraph_only());
    assert!(!StyleSubEditor::Border.is_paragraph_only());
    assert!(!StyleSubEditor::Language.is_paragraph_only());
    assert!(!StyleSubEditor::ShortcutKey.is_paragraph_only());
    assert!(StyleSubEditor::Paragraph.is_paragraph_only());
    assert!(StyleSubEditor::Tabs.is_paragraph_only());
    assert!(StyleSubEditor::Frame.is_paragraph_only());
    assert!(StyleSubEditor::Numbering.is_paragraph_only());
}

#[test]
fn non_destructive_round_trip_preserves_unknown_properties_and_writes_all_subeditors() {
    let session = EditorSession::new_blank(SessionConfig::default()).expect("blank session");
    let cat = catalog(Locale::En);
    let mut def = StyleDefinition::new(StyleKind::Paragraph, "LeadNote", "Lead Note");
    def.r_pr = vec![
        OoxmlProperty::flag("rtl"),
        OoxmlProperty::val("color", "112233"),
        OoxmlProperty::flag("vanish"),
        OoxmlProperty::val("kern", "24"),
        OoxmlProperty::with_attrs("lang", [("val", "pt-BR")]),
    ];
    def.p_pr = vec![
        OoxmlProperty::flag("snapToGrid"),
        OoxmlProperty::flag("keepNext"),
        OoxmlProperty::with_attrs("framePr", [("w", "2880"), ("wrap", "around")]),
    ];

    let mut draft = StyleFormatDraft::from_style_def(Some(&def), &session, Some("LeadNote"));
    assert!(draft.font.hidden);
    assert_eq!(draft.language.lang, "pt-BR");
    assert!(draft.frame.enabled);

    let r_pr = draft
        .build_r_pr(
            StyleRunPropInput {
                kind: StyleKind::Paragraph,
                font_family: "Georgia",
                font_size_pt: "12 pt",
                bold: true,
                italic: false,
                color_hex: "112233",
            },
            cat,
        )
        .expect("build_r_pr");
    assert!(r_pr.iter().any(|p| p.local_name == "rtl"));
    assert!(r_pr.iter().any(|p| p.local_name == "vanish"));
    assert!(r_pr.iter().any(
        |p| p.local_name == "kern" && p.attributes.get("val").map(String::as_str) == Some("24")
    ));

    draft.frame.remove_frame();
    let p_pr = draft
        .build_p_pr("center", "4 pt", "8 pt", cat)
        .expect("build_p_pr");
    assert!(p_pr.iter().any(|p| p.local_name == "snapToGrid"));
    assert!(p_pr.iter().any(|p| p.local_name == "keepNext"));
    assert!(!p_pr.iter().any(|p| p.local_name == "framePr"));
}

#[test]
fn option_b_per_edge_borders_and_presets_and_character_border_work() {
    let cat = catalog(Locale::En);
    let mut draft = StyleFormatDraft::default();
    assert_eq!(
        draft.borders.preset_kind(StyleKind::Paragraph),
        StyleBorderPreset::None
    );

    draft.borders.brush_style = "double".to_owned();
    draft.borders.brush_width_eighths = 12;
    draft.borders.brush_color = "2563EB".to_owned();
    draft
        .borders
        .toggle_or_paint_edge("top", cat)
        .expect("paint top border");

    draft.borders.brush_style = "dashed".to_owned();
    draft.borders.brush_width_eighths = 4;
    draft.borders.brush_color = "64748B".to_owned();
    draft
        .borders
        .toggle_or_paint_edge("bottom", cat)
        .expect("paint bottom border");

    assert_eq!(
        draft.borders.preset_kind(StyleKind::Paragraph),
        StyleBorderPreset::Custom
    );
    assert_eq!(
        draft.borders.top,
        Some(StyleBorderEdgeDraft {
            val: "double".to_owned(),
            size_eighths_pt: 12,
            space_pt: 4,
            color: "2563EB".to_owned(),
        })
    );
    assert_eq!(
        draft.borders.bottom,
        Some(StyleBorderEdgeDraft {
            val: "dashed".to_owned(),
            size_eighths_pt: 4,
            space_pt: 4,
            color: "64748B".to_owned(),
        })
    );

    // Toggle same brush on bottom removes bottom; changing brush restyles instead.
    draft
        .borders
        .toggle_or_paint_edge("bottom", cat)
        .expect("toggle bottom off");
    assert!(draft.borders.bottom.is_none());

    draft
        .borders
        .apply_box(StyleKind::Character, cat)
        .expect("character border box");
    assert_eq!(
        draft.borders.preset_kind(StyleKind::Character),
        StyleBorderPreset::Box
    );
    let r_pr = draft
        .build_r_pr(
            StyleRunPropInput {
                kind: StyleKind::Character,
                font_family: "Calibri",
                font_size_pt: "11 pt",
                bold: false,
                italic: false,
                color_hex: "auto",
            },
            cat,
        )
        .expect("char bdr rPr");
    assert!(r_pr.iter().any(|p| p.local_name == "bdr"));
}

#[test]
fn numbering_and_document_scoped_shortcut_emit_commands_and_detect_conflicts() {
    let mut draft = StyleFormatDraft::default();
    draft.numbering.mode = StyleNumberingMode::Preset;
    draft.numbering.preset_id = "decimalOutline".to_owned();
    draft.numbering.ilvl = 2;
    draft.numbering.dirty = true;

    let chord = ShortcutKeyChord {
        modifiers: KeyModifiers {
            primary: true,
            ctrl: false,
            shift: true,
            alt: false,
            meta: false,
        },
        key: KeyCode::Char('k'),
    };
    draft.shortcut.shortcut = Some(chord);
    draft.shortcut.dirty = true;
    draft.shortcut.pending_chord = Some(chord);
    draft.shortcut.doc_style_shortcuts.push((
        "OtherStyle".to_owned(),
        "Other Style".to_owned(),
        chord,
    ));

    let conflict = draft
        .shortcut
        .conflict("MyStyle", KeyPlatform::Windows, &CustomKeymap::default())
        .expect("conflict detected against document style");
    assert!(conflict.description.contains("Other Style"));

    let mut obj = serde_json::Map::new();
    draft
        .insert_command_fields(StyleKind::Paragraph, &mut obj, true)
        .expect("insert fields");
    assert_eq!(obj["numberingPreset"]["preset"], "decimalOutline");
    assert_eq!(obj["numberingPreset"]["ilvl"], 2);
    assert!(obj["shortcut"].is_object());
}
