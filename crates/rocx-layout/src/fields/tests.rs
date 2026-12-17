use std::collections::{BTreeMap, BTreeSet};

use rocx_contracts::{NodeId, PartId};

use super::{
    FieldEvalCtx, FieldEvalRuntime, FieldKind, FieldSettlementState, PackageMetadata,
    ParagraphPageInfo, ResolvedInlinePiece, collect_ref_targets_from_tokens,
    compute_blocked_ref_bookmarks, detect_toc_regions, parse_field_instruction,
    resolve_paragraph_tokens,
};
use crate::cascade::ResolvedRunStyle;
use crate::limits::{
    MAX_BOOKMARK_TEXT_BYTES, MAX_FIELD_EXPANSION_DEPTH, MAX_PARAGRAPH_REF_OUTPUT_BYTES,
};
use crate::model::BookmarkPageLocation;
use crate::numbering::NumberFormat;
use crate::walker::{FldCharKind, InlineToken, WalkedParagraph};

fn edge_set(items: &[&str]) -> BTreeSet<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn compute_blocked_ref_bookmarks_marks_cycles_reachers_and_excess_depth() {
    let mut edges = BTreeMap::new();
    edges.insert("cycA".to_owned(), edge_set(&["cycB"]));
    edges.insert("cycB".to_owned(), edge_set(&["cycA"]));
    edges.insert("reacher".to_owned(), edge_set(&["cycA", "safe"]));
    edges.insert("selfBm".to_owned(), edge_set(&["selfBm"]));
    edges.insert("safe".to_owned(), edge_set(&["leaf"]));
    edges.insert("leaf".to_owned(), BTreeSet::new());

    // Chain of exactly MAX_FIELD_EXPANSION_DEPTH edges (d0 -> d1 -> ... -> d16) is allowed.
    for i in 0..MAX_FIELD_EXPANSION_DEPTH {
        edges.insert(format!("d{i:02}"), edge_set(&[&format!("d{:02}", i + 1)]));
    }
    edges.insert(
        format!("d{:02}", MAX_FIELD_EXPANSION_DEPTH),
        BTreeSet::new(),
    );

    // Chain of MAX_FIELD_EXPANSION_DEPTH + 1 edges blocks only top node e00.
    for i in 0..=MAX_FIELD_EXPANSION_DEPTH {
        edges.insert(format!("e{i:02}"), edge_set(&[&format!("e{:02}", i + 1)]));
    }

    // Deep 2000-node chain verifies iterative DFS never stack-overflows.
    for i in 0..2_000 {
        edges.insert(
            format!("long{i:04}"),
            edge_set(&[&format!("long{:04}", i + 1)]),
        );
    }

    let blocked = compute_blocked_ref_bookmarks(&edges);
    assert!(blocked.contains("cycA"));
    assert!(blocked.contains("cycB"));
    assert!(blocked.contains("reacher"));
    assert!(blocked.contains("selfBm"));
    assert!(!blocked.contains("safe"));
    assert!(!blocked.contains("leaf"));
    assert!(!blocked.contains("d00"));
    assert!(blocked.contains("e00"));
    assert!(!blocked.contains("e01"));
    assert!(blocked.contains("long0000"));
    assert!(!blocked.contains(&format!("long{:04}", 2_000 - MAX_FIELD_EXPANSION_DEPTH)));
}

#[test]
fn collect_ref_targets_handles_simple_complex_and_depth_cap() {
    let style = ResolvedRunStyle::default();
    let mut tokens = vec![
        InlineToken::FldSimple {
            node_id: NodeId(1),
            instr: r#" REF "bmSimple" "#.to_owned(),
            cached_tokens: Vec::new(),
            utf16_start: 0,
            cached_utf16_len: 0,
            style: style.clone(),
            hyperlink: None,
            revision_decoration: None,
        },
        InlineToken::FldChar {
            node_id: NodeId(2),
            kind: FldCharKind::Begin,
            utf16_offset: 0,
            legacy_form: None,
            style: style.clone(),
        },
        InlineToken::InstrText {
            text: " REF bmComplex ".to_owned(),
            style: style.clone(),
        },
        InlineToken::FldChar {
            node_id: NodeId(3),
            kind: FldCharKind::Separate,
            utf16_offset: 0,
            legacy_form: None,
            style: style.clone(),
        },
    ];
    // Nest beyond MAX_FIELD_EXPANSION_DEPTH to verify over-depth fields are skipped cleanly.
    for i in 0..(MAX_FIELD_EXPANSION_DEPTH + 2) {
        tokens.push(InlineToken::FldChar {
            node_id: NodeId((10 + i) as u64),
            kind: FldCharKind::Begin,
            utf16_offset: 0,
            legacy_form: None,
            style: style.clone(),
        });
        tokens.push(InlineToken::InstrText {
            text: format!(" REF bmDeep{i} "),
            style: style.clone(),
        });
    }
    for i in 0..(MAX_FIELD_EXPANSION_DEPTH + 2) {
        tokens.push(InlineToken::FldChar {
            node_id: NodeId((100 + i) as u64),
            kind: FldCharKind::End,
            utf16_offset: 0,
            legacy_form: None,
            style: style.clone(),
        });
    }
    tokens.push(InlineToken::FldChar {
        node_id: NodeId(4),
        kind: FldCharKind::End,
        utf16_offset: 0,
        legacy_form: None,
        style,
    });

    let mut out = BTreeSet::new();
    collect_ref_targets_from_tokens(&tokens, &mut out);
    assert!(out.contains("bmSimple"));
    assert!(out.contains("bmComplex"));
    assert!(!out.contains(&format!("bmDeep{}", MAX_FIELD_EXPANSION_DEPTH)));
}

#[test]
fn resolve_paragraph_ref_enforces_owned_visited_and_byte_budget() {
    let style = ResolvedRunStyle::default();
    let part_id = PartId::new("word/document.xml").expect("part");
    let payload = "x".repeat(MAX_BOOKMARK_TEXT_BYTES);
    let mut settlement = FieldSettlementState::default();
    for i in 0..6 {
        let name = format!("bm{i}");
        settlement.bookmarks.insert(
            name.clone(),
            BookmarkPageLocation {
                name,
                part_id: part_id.clone(),
                paragraph_id: NodeId(1 + i),
                page_index: 0,
                display_page_number: "1".to_owned(),
                end_page_index: 0,
                end_display_page_number: "1".to_owned(),
                outline_level: None,
                text: payload.clone(),
            },
        );
    }
    let mk_ref = |nid: u64, target: &str, cached: &str| InlineToken::FldSimple {
        node_id: NodeId(nid),
        instr: format!("REF {target}"),
        cached_tokens: vec![InlineToken::Text {
            node_id: NodeId(nid + 100),
            text: cached.to_owned(),
            utf16_start: 0,
            utf16_len: cached.len() as u32,
            style: style.clone(),
            hyperlink: None,
            vanish: false,
            bidi_dir: None,
            revision_decoration: None,
        }],
        utf16_start: 0,
        cached_utf16_len: cached.len() as u32,
        style: style.clone(),
        hyperlink: None,
        revision_decoration: None,
    };
    let walked = WalkedParagraph {
        tokens: vec![
            mk_ref(1, "bm0", "cached0"),
            mk_ref(2, "bm1", "cached1"),
            mk_ref(3, "bm1", "dupCached1"),
            mk_ref(4, "bm2", "cached2"),
            mk_ref(5, "bm3", "cached3"),
            mk_ref(6, "bm4", "overBudget"),
            mk_ref(7, "bm5", "ownedCached"),
        ],
        total_utf16_len: 0,
        sdt_controls: Vec::new(),
        bookmark_spans: vec![("bm5".to_owned(), 0, 0)],
        bookmark_start_ids: Vec::new(),
        bookmark_end_ids: Vec::new(),
        comment_spans: Vec::new(),
        change_markers: Vec::new(),
        ppr_change_author: None,
    };
    let meta = PackageMetadata::default();
    let page_info = ParagraphPageInfo {
        page_index: 0,
        display_page_number: 1,
        formatted_page_number: "1".to_owned(),
        section_index: 0,
        section_page_count: 1,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    };
    let overrides = BTreeMap::new();
    let aliases = BTreeMap::new();
    let mut seq = BTreeMap::new();
    let mut tc = Vec::new();
    let mut xe = Vec::new();
    let mut seq_entries = Vec::new();
    let mut citation_tags = Vec::new();
    let mut runtime = FieldEvalRuntime::default();
    let mut ctx = FieldEvalCtx {
        metadata: &meta,
        settlement: &settlement,
        page_info: &page_info,
        current_paragraph_id: None,
        document_filename: None,
        reference_datetime: None,
        field_overrides: &overrides,
        style_aliases: &aliases,
        is_pass_two: true,
        seq_counters: &mut seq,
        extra_tc_entries: &mut tc,
        extra_xe_entries: &mut xe,
        extra_seq_entries: &mut seq_entries,
        table_formula_results: None,
        bibliography: None,
        extra_citation_tags: &mut citation_tags,
        user_identity: None,
        user_address: None,
        package_byte_size: None,
        current_outline_level: None,
        mail_merge_preview: None,
        runtime: &mut runtime,
    };
    let pieces = resolve_paragraph_tokens(&walked, &mut ctx);
    let texts: Vec<&str> = pieces
        .iter()
        .filter_map(|p| match p {
            ResolvedInlinePiece::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    // 4 * 4096 = 16384 == MAX_PARAGRAPH_REF_OUTPUT_BYTES; duplicate bm1, 5th bm4, and owned bm5 fall back.
    assert_eq!(texts.len(), 7);
    assert_eq!(texts[0].len(), MAX_BOOKMARK_TEXT_BYTES);
    assert_eq!(texts[1].len(), MAX_BOOKMARK_TEXT_BYTES);
    assert_eq!(texts[2], "dupCached1");
    assert_eq!(texts[3].len(), MAX_BOOKMARK_TEXT_BYTES);
    assert_eq!(texts[4].len(), MAX_BOOKMARK_TEXT_BYTES);
    assert_eq!(texts[5], "overBudget");
    assert_eq!(texts[6], "ownedCached");
    assert_eq!(
        texts[0].len() + texts[1].len() + texts[3].len() + texts[4].len(),
        MAX_PARAGRAPH_REF_OUTPUT_BYTES
    );
}

#[test]
fn field_switch_flags_do_not_consume_positional_arguments() {
    assert_eq!(
        parse_field_instruction(r"STYLEREF \l Heading1"),
        FieldKind::StyleRef {
            style_name: "Heading1".to_owned(),
            last_on_page: true,
            number_only: false,
        }
    );
    assert_eq!(
        parse_field_instruction(r#"STYLEREF "Heading 1" \l"#),
        FieldKind::StyleRef {
            style_name: "Heading 1".to_owned(),
            last_on_page: true,
            number_only: false,
        }
    );
    assert_eq!(
        parse_field_instruction(r"REF \p \n bm"),
        FieldKind::Ref {
            bookmark: "bm".to_owned(),
            hyperlink: false,
            relative_position: true,
        }
    );
    assert_eq!(
        parse_field_instruction(r"PAGEREF \p bm"),
        FieldKind::PageRef {
            bookmark: "bm".to_owned(),
            format: None,
            hyperlink: false,
            relative_position: true,
        }
    );
    assert_eq!(
        parse_field_instruction(r#"XE \b \n "IndexItem""#),
        FieldKind::Xe {
            text: "IndexItem".to_owned(),
            main_entry: "IndexItem".to_owned(),
            sub_entry: None,
            sub_sub_entry: None,
            cross_ref_text: None,
            range_bookmark: None,
            bold_page: true,
            italic_page: false,
            entry_type: None,
        }
    );
    assert_eq!(
        parse_field_instruction(r"SEQ \n Figure"),
        FieldKind::Seq {
            identifier: "FIGURE".to_owned(),
            repeat_current: false,
            reset_to: None,
            hide: false,
            format: None,
            picture: None,
        }
    );
    assert_eq!(
        parse_field_instruction(r#"TC \l 2 "Chapter""#),
        FieldKind::Tc {
            text: "Chapter".to_owned(),
            level: 2,
            identifier: None,
        }
    );
    assert_eq!(
        parse_field_instruction(r#"HYPERLINK \n "https://example.com""#),
        FieldKind::Hyperlink {
            target: Some(std::sync::Arc::from("https://example.com")),
        }
    );
    assert_eq!(
        parse_field_instruction(r#"HYPERLINK \l "localBm""#),
        FieldKind::Hyperlink {
            target: Some(std::sync::Arc::from("#localBm")),
        }
    );
}

#[test]
fn detect_toc_regions_tracks_over_depth_nested_fields() {
    let style = ResolvedRunStyle::default();
    let p0 = vec![
        InlineToken::FldChar {
            node_id: NodeId(1),
            kind: FldCharKind::Begin,
            utf16_offset: 0,
            legacy_form: None,
            style: style.clone(),
        },
        InlineToken::InstrText {
            text: r#" TOC \o "1-3" "#.to_owned(),
            style: style.clone(),
        },
        InlineToken::FldChar {
            node_id: NodeId(2),
            kind: FldCharKind::Separate,
            utf16_offset: 0,
            legacy_form: None,
            style: style.clone(),
        },
    ];

    // Paragraph 1 has 20 nested fields (> MAX_FIELD_EXPANSION_DEPTH = 16) inside TOC body.
    let mut p1 = Vec::new();
    for i in 0..20 {
        p1.push(InlineToken::FldChar {
            node_id: NodeId(100 + i),
            kind: FldCharKind::Begin,
            utf16_offset: 0,
            legacy_form: None,
            style: style.clone(),
        });
        p1.push(InlineToken::InstrText {
            text: " PAGE ".to_owned(),
            style: style.clone(),
        });
    }
    for i in 0..20 {
        p1.push(InlineToken::FldChar {
            node_id: NodeId(200 + i),
            kind: FldCharKind::End,
            utf16_offset: 0,
            legacy_form: None,
            style: style.clone(),
        });
    }

    let p2 = vec![InlineToken::FldChar {
        node_id: NodeId(3),
        kind: FldCharKind::End,
        utf16_offset: 0,
        legacy_form: None,
        style,
    }];

    let regions = detect_toc_regions(&[&p0, &p1, &p2]);
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].start_para_idx, 0);
    assert_eq!(regions[0].end_para_idx, 2);
    assert_eq!(regions[0].spec.outline_range, Some((1, 3)));
}

#[test]
fn parse_field_instruction_covers_switches_disallowed_and_malformed_inputs() {
    assert_eq!(parse_field_instruction(""), FieldKind::Inert);
    assert_eq!(
        parse_field_instruction("= 1 + 2"),
        FieldKind::Formula {
            expr: "=1 + 2".to_owned(),
            number_format: None,
        }
    );
    assert_eq!(parse_field_instruction("=DDEAUTO()"), FieldKind::Inert);
    assert_eq!(
        parse_field_instruction(r#"TITLE "unclosed"#),
        FieldKind::Inert
    );
    assert_eq!(
        parse_field_instruction(&"X".repeat(super::MAX_FIELD_INSTR_LEN + 1)),
        FieldKind::Inert
    );
    assert_eq!(
        parse_field_instruction("DDEAUTO Word System"),
        FieldKind::Inert
    );
    assert_eq!(
        parse_field_instruction("INCLUDETEXT C:\\secret.txt"),
        FieldKind::Inert
    );
    assert_eq!(
        parse_field_instruction(r##"PAGE \* Roman \# "#,##0""##),
        FieldKind::Page {
            format: Some(NumberFormat::UpperRoman),
            picture: Some("#,##0".to_owned()),
        }
    );
    assert_eq!(
        parse_field_instruction(r#"NUMPAGES \* alphabEtic"#),
        FieldKind::NumPages {
            format: Some(NumberFormat::LowerLetter),
            picture: None,
        }
    );
    assert_eq!(
        parse_field_instruction(r#"SECTIONPAGES \* ALPHABETIC"#),
        FieldKind::SectionPages {
            format: Some(NumberFormat::UpperLetter),
            picture: None,
        }
    );
    assert_eq!(
        parse_field_instruction(r#"SECTIONPAGES \* UNKNOWNFMT"#),
        FieldKind::SectionPages {
            format: None,
            picture: None,
        }
    );
    assert_eq!(
        parse_field_instruction(r#"SECTION \* roman"#),
        FieldKind::Section {
            format: Some(NumberFormat::LowerRoman),
            picture: None,
        }
    );
    assert_eq!(
        parse_field_instruction(r#"DATE \@ "MMMM d, yyyy""#),
        FieldKind::Date {
            picture: Some("MMMM d, yyyy".to_owned()),
        }
    );
    assert_eq!(
        parse_field_instruction(r#"TIME \@ "h:mm am/pm""#),
        FieldKind::Time {
            picture: Some("h:mm am/pm".to_owned()),
        }
    );
    assert_eq!(
        parse_field_instruction(r#"DOCPROPERTY "Company""#),
        FieldKind::DocProperty {
            name: "Company".to_owned(),
        }
    );
    assert_eq!(
        parse_field_instruction(r"FILENAME \p"),
        FieldKind::FileName { include_path: true }
    );
    assert_eq!(
        parse_field_instruction(r#"SEQ Table \r 4 \c \h \* Arabic"#),
        FieldKind::Seq {
            identifier: "TABLE".to_owned(),
            repeat_current: true,
            reset_to: Some(4),
            hide: true,
            format: Some(NumberFormat::Decimal),
            picture: None,
        }
    );
    assert_eq!(
        parse_field_instruction("FORMCHECKBOX"),
        FieldKind::FormCheckBox
    );
    assert_eq!(
        parse_field_instruction("FORMDROPDOWN"),
        FieldKind::FormDropDown
    );
    assert_eq!(parse_field_instruction("FORMTEXT"), FieldKind::FormText);
    assert_eq!(
        parse_field_instruction(r#"HYPERLINK "javascript:alert(1)""#),
        FieldKind::Hyperlink { target: None }
    );
    assert!(matches!(
        parse_field_instruction(r#"TOC \o "2-4" \t "Head1,1,Head2,2" \n \h \u"#),
        FieldKind::Toc(spec) if spec.outline_range == Some((2, 4)) && spec.omit_page_levels.is_some() && spec.custom_styles.get("head1") == Some(&1)
    ));
}

#[test]
fn numeric_datetime_and_dynamic_field_evaluation_edge_cases() {
    use super::{
        FieldDateTime, format_datetime, format_numeric_picture, format_numeric_str_picture,
    };
    use crate::walker::{LegacyFormField, LegacyFormKind};

    assert_eq!(format_numeric_picture(f64::NAN, "#,##0"), None);
    assert_eq!(format_numeric_picture(12.34, ""), None);
    assert_eq!(
        format_numeric_picture(1234567.891, r##""#,##0.00""##),
        Some("1,234,567.89".to_owned())
    );
    assert_eq!(
        format_numeric_picture(-4200.5, "#,##0.0"),
        Some("-4,200.5".to_owned())
    );
    assert_eq!(
        format_numeric_str_picture("  9876.5 ", "#,##0.00"),
        Some("9,876.50".to_owned())
    );
    assert_eq!(format_numeric_str_picture("not-a-num", "0"), None);

    let dt = FieldDateTime {
        year: 2026,
        month: 11,
        day: 5,
        hour: 15,
        minute: 4,
        second: 9,
    };
    assert_eq!(
        format_datetime(dt, "yyyy-MM-dd HH:mm:ss 'literal'"),
        "2026-11-05 15:04:09 literal"
    );
    assert_eq!(
        format_datetime(dt, "yy MMM MMMM M d h:mm AM/PM"),
        "26 Nov November 11 5 3:04 PM"
    );

    let mut meta = PackageMetadata {
        title: Some("Spec Title".to_owned()),
        author: Some("Author".to_owned()),
        subject: Some("Subj".to_owned()),
        keywords: Some("kw".to_owned()),
        last_saved_by: Some("Editor".to_owned()),
        comments: Some("Notes".to_owned()),
        created: Some("2026-01-01".to_owned()),
        modified: Some("2026-01-02".to_owned()),
        custom_properties: BTreeMap::from([("project".to_owned(), "Rocx".to_owned())]),
        ..PackageMetadata::default()
    };
    assert_eq!(meta.get_property("TITLE"), Some("Spec Title"));
    assert_eq!(meta.get_property("creator"), Some("Author"));
    assert_eq!(meta.get_property("lastSavedBy"), Some("Editor"));
    assert_eq!(meta.get_property("project"), Some("Rocx"));
    assert_eq!(meta.get_property("__proto__"), None);
    meta.custom_properties
        .insert("empty".to_owned(), String::new());
    assert_eq!(meta.get_property("empty"), Some(""));

    let style = ResolvedRunStyle::default();
    let mut settlement = FieldSettlementState {
        total_pages: 7,
        style_occurrences: BTreeMap::from([(
            "heading1".to_owned(),
            vec![(0, "Sec 1".to_owned()), (0, "Sec 1b".to_owned())],
        )]),
        ..FieldSettlementState::default()
    };
    settlement.bookmarks.insert(
        "mark".to_owned(),
        BookmarkPageLocation {
            name: "mark".to_owned(),
            part_id: PartId::new("word/document.xml").unwrap(),
            paragraph_id: NodeId(1),
            page_index: 2,
            display_page_number: "3".to_owned(),
            end_page_index: 2,
            end_display_page_number: "3".to_owned(),
            outline_level: None,
            text: "Marked".to_owned(),
        },
    );
    let page_info = ParagraphPageInfo {
        page_index: 1,
        display_page_number: 2,
        formatted_page_number: "2".to_owned(),
        section_index: 1,
        section_page_count: 5,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    };
    let overrides = BTreeMap::from([("DATE".to_owned(), "OVERRIDE".to_owned())]);
    let aliases = BTreeMap::new();
    let mut seq = BTreeMap::new();
    let mut tc = Vec::new();
    let mut xe = Vec::new();
    let make_simple = |id: u64, instr: &str| InlineToken::FldSimple {
        node_id: NodeId(id),
        instr: instr.to_owned(),
        cached_tokens: Vec::new(),
        utf16_start: 0,
        cached_utf16_len: 0,
        style: style.clone(),
        hyperlink: None,
        revision_decoration: None,
    };
    let form_tokens = vec![
        make_simple(1, "NUMPAGES"),
        make_simple(2, "SECTIONPAGES"),
        make_simple(3, "SECTION"),
        make_simple(4, "FILENAME"),
        make_simple(5, r"FILENAME \p"),
        make_simple(6, "DATE"),
        make_simple(7, "PAGEREF mark"),
        make_simple(8, "STYLEREF heading1"),
        make_simple(9, "SEQ Fig"),
        make_simple(10, "SEQ Fig \\c"),
        InlineToken::FldChar {
            node_id: NodeId(11),
            kind: FldCharKind::Begin,
            utf16_offset: 0,
            legacy_form: Some(LegacyFormField {
                fld_char_id: NodeId(11),
                name: Some(std::sync::Arc::from("cb")),
                enabled: true,
                kind: LegacyFormKind::CheckBox { checked: true },
            }),
            style: style.clone(),
        },
        InlineToken::InstrText {
            text: "FORMCHECKBOX".to_owned(),
            style: style.clone(),
        },
        InlineToken::FldChar {
            node_id: NodeId(12),
            kind: FldCharKind::End,
            utf16_offset: 0,
            legacy_form: None,
            style: style.clone(),
        },
    ];
    let walked = WalkedParagraph {
        tokens: form_tokens,
        total_utf16_len: 0,
        sdt_controls: Vec::new(),
        bookmark_spans: Vec::new(),
        bookmark_start_ids: Vec::new(),
        bookmark_end_ids: Vec::new(),
        comment_spans: Vec::new(),
        change_markers: Vec::new(),
        ppr_change_author: None,
    };
    let mut seq_entries = Vec::new();
    let mut citation_tags = Vec::new();
    let mut runtime = FieldEvalRuntime::default();
    let mut ctx = FieldEvalCtx {
        metadata: &meta,
        settlement: &settlement,
        page_info: &page_info,
        current_paragraph_id: None,
        document_filename: Some("C:/docs/spec.docx"),
        reference_datetime: Some(dt),
        field_overrides: &overrides,
        style_aliases: &aliases,
        is_pass_two: true,
        seq_counters: &mut seq,
        extra_tc_entries: &mut tc,
        extra_xe_entries: &mut xe,
        extra_seq_entries: &mut seq_entries,
        table_formula_results: None,
        bibliography: None,
        extra_citation_tags: &mut citation_tags,
        user_identity: None,
        user_address: None,
        package_byte_size: None,
        current_outline_level: None,
        mail_merge_preview: None,
        runtime: &mut runtime,
    };
    let pieces = resolve_paragraph_tokens(&walked, &mut ctx);
    let texts: Vec<&str> = pieces
        .iter()
        .filter_map(|p| match p {
            ResolvedInlinePiece::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        texts,
        vec![
            "7",
            "5",
            "2",
            "spec.docx",
            "C:/docs/spec.docx",
            "OVERRIDE",
            "3",
            "Sec 1b",
            "1",
            "1",
            "\u{2612}",
        ]
    );
}

fn build_doc_props_test_pkg(modeled: bool) -> rocx_store::OoxmlPackage {
    use rocx_store::WML_NS;

    use crate::tests::{ExtraTestPart, build_test_pkg_extra};

    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
    );
    let settings = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>"#
    );
    let core_xml = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" "#,
        r#"xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/">"#,
        r#"<dc:title><x>Nested </x>Spec</dc:title><dc:creator>Ada</dc:creator>"#,
        r#"<dc:subject>Layout</dc:subject><cp:keywords>k1</cp:keywords>"#,
        r#"<cp:lastModifiedBy>Bob</cp:lastModifiedBy><dc:description>Notes</dc:description>"#,
        r#"<dcterms:created>2025-01-02T03:04:05Z</dcterms:created>"#,
        r#"<dcterms:modified>2025-02-03T04:05:06Z</dcterms:modified>"#,
        r#"<dc:language/><cp:revision>3</cp:revision></cp:coreProperties>"#,
    );
    let app_xml = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<Properties><Company><Sub>Acme</Sub></Company><Empty/><constructor>bad</constructor></Properties>"#,
    );
    let custom_xml = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<Properties xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes">"#,
        r#"<property name="Project"><vt:lpwstr>Rocx</vt:lpwstr></property>"#,
        r#"<property name="Blank"><vt:lpwstr>  </vt:lpwstr></property>"#,
        r#"<property name="__proto__"><vt:lpwstr>bad</vt:lpwstr></property>"#,
        r#"<property><vt:lpwstr>no-name</vt:lpwstr></property><other/></Properties>"#,
    );
    let (core_ct, app_ct, custom_ct) = if modeled {
        (
            "application/vnd.openxmlformats-package.core-properties+xml",
            "application/vnd.openxmlformats-officedocument.extended-properties+xml",
            "application/vnd.openxmlformats-officedocument.custom-properties+xml",
        )
    } else {
        (
            "application/octet-stream",
            "application/octet-stream",
            "application/octet-stream",
        )
    };
    let extras = [
        ExtraTestPart {
            part_path: "docProps/Core.xml",
            content_type: core_ct,
            rel_id: "rId10",
            rel_type: "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties",
            target: "../docProps/Core.xml",
            xml: core_xml,
        },
        ExtraTestPart {
            part_path: "docProps/app.xml",
            content_type: app_ct,
            rel_id: "rId11",
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties",
            target: "../docProps/app.xml",
            xml: app_xml,
        },
        ExtraTestPart {
            part_path: "docProps/custom.xml",
            content_type: custom_ct,
            rel_id: "rId12",
            rel_type: "http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties",
            target: "../docProps/custom.xml",
            xml: custom_xml,
        },
    ];
    build_test_pkg_extra(&doc, &styles, &settings, None, None, &extras)
}

#[test]
fn package_metadata_extracts_modeled_and_raw_doc_props_with_sanitization() {
    for modeled in [true, false] {
        let pkg = build_doc_props_test_pkg(modeled);
        let meta = PackageMetadata::from_package(&pkg);
        assert_eq!(meta.get_property("title"), Some("Nested Spec"));
        assert_eq!(meta.get_property("creator"), Some("Ada"));
        assert_eq!(meta.get_property("subject"), Some("Layout"));
        assert_eq!(meta.get_property("keywords"), Some("k1"));
        assert_eq!(meta.get_property("lastModifiedBy"), Some("Bob"));
        assert_eq!(meta.get_property("description"), Some("Notes"));
        assert_eq!(meta.get_property("created"), Some("2025-01-02T03:04:05Z"));
        assert_eq!(meta.get_property("modified"), Some("2025-02-03T04:05:06Z"));
        assert_eq!(meta.get_property("company"), Some("Acme"));
        assert_eq!(meta.get_property("project"), Some("Rocx"));
        assert_eq!(meta.get_property("__proto__"), None);
        assert_eq!(meta.get_property("constructor"), None);
        assert_eq!(meta.get_property("prototype"), None);
        assert_eq!(meta.get_property("blank"), None);
    }
}

#[test]
fn nested_complex_fields_depth_skip_cached_pieces_and_form_text() {
    use std::sync::Arc;

    use rocx_contracts::{AuthorColorIndex, RevisionDecoration, RevisionKind};
    use rocx_store::OoxmlPackage;

    use crate::walker::{InlineBreakKind, LegacyFormField, LegacyFormKind};

    let dummy_elem = Arc::new(OoxmlPackage::new_blank().main_part().root.clone());
    let style = ResolvedRunStyle::default();
    let rev = Some(RevisionDecoration {
        kind: RevisionKind::Insertion,
        author_color: AuthorColorIndex(0),
    });
    let mk_char =
        |id: u64, kind: FldCharKind, form: Option<LegacyFormField>| InlineToken::FldChar {
            node_id: NodeId(id),
            kind,
            utf16_offset: 0,
            legacy_form: form,
            style: style.clone(),
        };
    let mk_instr = |s: &str| InlineToken::InstrText {
        text: s.to_owned(),
        style: style.clone(),
    };
    let mk_simple =
        |id: u64, instr: &str, cached_tokens: Vec<InlineToken>| InlineToken::FldSimple {
            node_id: NodeId(id),
            instr: instr.to_owned(),
            cached_tokens,
            utf16_start: 0,
            cached_utf16_len: 1,
            style: style.clone(),
            hyperlink: None,
            revision_decoration: None,
        };
    let mk_text =
        |id: u64, s: &str, vanish: bool, dec: Option<RevisionDecoration>| InlineToken::Text {
            node_id: NodeId(id),
            text: s.to_owned(),
            utf16_start: 0,
            utf16_len: s.len() as u32,
            style: style.clone(),
            hyperlink: None,
            vanish,
            bidi_dir: None,
            revision_decoration: dec,
        };

    let cached_all_variants = vec![
        mk_text(101, "vis", false, None),
        mk_text(102, "hid", true, None),
        InlineToken::Tab {
            node_id: NodeId(103),
            utf16_start: 3,
            style: style.clone(),
            hyperlink: None,
            vanish: false,
            revision_decoration: None,
        },
        InlineToken::Break {
            node_id: NodeId(104),
            kind: InlineBreakKind::Line,
            utf16_start: 4,
            style: style.clone(),
            vanish: false,
            revision_decoration: None,
        },
        InlineToken::SoftHyphen {
            node_id: NodeId(105),
            utf16_start: 5,
            style: style.clone(),
            vanish: false,
            revision_decoration: None,
        },
        InlineToken::Drawing {
            node_id: NodeId(106),
            element: Arc::clone(&dummy_elem),
            is_anchored: false,
            utf16_start: 6,
            style: style.clone(),
            vanish: false,
            revision_decoration: None,
        },
        InlineToken::Math {
            node_id: NodeId(107),
            element: Arc::clone(&dummy_elem),
            is_display: false,
            utf16_start: 7,
            style: style.clone(),
            vanish: false,
            revision_decoration: None,
        },
        InlineToken::NoteReference {
            node_id: NodeId(108),
            note_id: 1,
            is_footnote: true,
            custom_mark_follows: false,
            is_note_ref_marker: false,
            utf16_start: 8,
            utf16_len: 1,
            style: style.clone(),
            hyperlink: None,
            vanish: false,
            revision_decoration: rev,
        },
    ];

    let mut tokens = vec![
        // Nested complex + FldSimple in instruction buffer expands to "TITLE".
        mk_char(1, FldCharKind::Begin, None),
        mk_char(2, FldCharKind::Begin, None),
        mk_instr(r#"DOCPROPERTY "p""#),
        mk_char(3, FldCharKind::Separate, None),
        mk_char(4, FldCharKind::End, None),
        mk_simple(5, r#"DOCPROPERTY "q""#, Vec::new()),
        mk_char(6, FldCharKind::Separate, None),
        mk_char(7, FldCharKind::End, None),
        // Complex result containing FldSimple with all 8 ResolvedInlinePiece kinds + nested complex field.
        mk_char(10, FldCharKind::Begin, None),
        mk_instr("UNKNOWN_OUTER"),
        mk_char(11, FldCharKind::Separate, None),
        mk_simple(12, "UNKNOWN_INNER", cached_all_variants),
        mk_char(13, FldCharKind::Begin, None),
        mk_instr("UNKNOWN_C"),
        mk_char(14, FldCharKind::Separate, None),
        mk_text(15, "c", false, rev),
        mk_char(16, FldCharKind::End, None),
        mk_char(17, FldCharKind::End, None),
        // FORMTEXT variants: cached text, legacy default text, empty fallback.
        mk_char(20, FldCharKind::Begin, None),
        mk_instr("FORMTEXT"),
        mk_char(21, FldCharKind::Separate, None),
        mk_text(22, "filled", false, None),
        mk_char(23, FldCharKind::End, None),
        mk_char(
            24,
            FldCharKind::Begin,
            Some(LegacyFormField {
                fld_char_id: NodeId(24),
                name: None,
                enabled: true,
                kind: LegacyFormKind::TextInput {
                    default_text: "def".to_owned(),
                },
            }),
        ),
        mk_instr("FORMTEXT"),
        mk_char(25, FldCharKind::Separate, None),
        mk_char(26, FldCharKind::End, None),
        mk_char(27, FldCharKind::Begin, None),
        mk_instr("FORMTEXT"),
        mk_char(28, FldCharKind::Separate, None),
        mk_char(29, FldCharKind::End, None),
        // TC / XE field instructions.
        mk_simple(30, r#"TC "Topic" \f C \l 2"#, Vec::new()),
        mk_simple(31, r#"XE "IndexEntry""#, Vec::new()),
    ];

    // Exceed MAX_FIELD_EXPANSION_DEPTH so skip_balanced_field consumes excess nesting safely.
    for i in 0..=(MAX_FIELD_EXPANSION_DEPTH + 1) {
        tokens.push(mk_char(200 + i as u64, FldCharKind::Begin, None));
    }
    tokens.push(mk_instr("PAGE"));
    tokens.push(mk_char(299, FldCharKind::Separate, None));
    tokens.push(mk_text(300, "deep", false, None));
    for i in 0..=(MAX_FIELD_EXPANSION_DEPTH + 1) {
        tokens.push(mk_char(400 + i as u64, FldCharKind::End, None));
    }

    let walked = WalkedParagraph {
        tokens,
        total_utf16_len: 0,
        sdt_controls: Vec::new(),
        bookmark_spans: Vec::new(),
        bookmark_start_ids: Vec::new(),
        bookmark_end_ids: Vec::new(),
        comment_spans: Vec::new(),
        change_markers: Vec::new(),
        ppr_change_author: None,
    };
    let meta = PackageMetadata {
        title: Some("ResolvedTitle".to_owned()),
        custom_properties: BTreeMap::from([
            ("p".to_owned(), "TI".to_owned()),
            ("q".to_owned(), "TLE".to_owned()),
        ]),
        ..PackageMetadata::default()
    };
    let settlement = FieldSettlementState::default();
    let page_info = ParagraphPageInfo {
        page_index: 0,
        display_page_number: 1,
        formatted_page_number: "1".to_owned(),
        section_index: 0,
        section_page_count: 1,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    };
    let overrides = BTreeMap::new();
    let aliases = BTreeMap::new();
    let mut seq = BTreeMap::new();
    let mut tc = Vec::new();
    let mut xe = Vec::new();
    let mut seq_entries = Vec::new();
    let mut citation_tags = Vec::new();
    let mut runtime = FieldEvalRuntime::default();
    let mut ctx = FieldEvalCtx {
        metadata: &meta,
        settlement: &settlement,
        page_info: &page_info,
        current_paragraph_id: None,
        document_filename: None,
        reference_datetime: None,
        field_overrides: &overrides,
        style_aliases: &aliases,
        is_pass_two: true,
        seq_counters: &mut seq,
        extra_tc_entries: &mut tc,
        extra_xe_entries: &mut xe,
        extra_seq_entries: &mut seq_entries,
        table_formula_results: None,
        bibliography: None,
        extra_citation_tags: &mut citation_tags,
        user_identity: None,
        user_address: None,
        package_byte_size: None,
        current_outline_level: None,
        mail_merge_preview: None,
        runtime: &mut runtime,
    };

    let pieces = resolve_paragraph_tokens(&walked, &mut ctx);
    let texts: Vec<&str> = pieces
        .iter()
        .filter_map(|p| match p {
            ResolvedInlinePiece::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["ResolvedTitle", "vis", "c", "filled", "def"]);
    assert!(
        pieces
            .iter()
            .any(|p| matches!(p, ResolvedInlinePiece::Hidden { .. }))
    );
    assert!(
        pieces
            .iter()
            .any(|p| matches!(p, ResolvedInlinePiece::Tab { .. }))
    );
    assert!(
        pieces
            .iter()
            .any(|p| matches!(p, ResolvedInlinePiece::Break { .. }))
    );
    assert!(
        pieces
            .iter()
            .any(|p| matches!(p, ResolvedInlinePiece::SoftHyphen { .. }))
    );
    assert!(
        pieces
            .iter()
            .any(|p| matches!(p, ResolvedInlinePiece::Drawing { .. }))
    );
    assert!(
        pieces
            .iter()
            .any(|p| matches!(p, ResolvedInlinePiece::Math { .. }))
    );
    assert!(
        pieces
            .iter()
            .any(|p| matches!(p, ResolvedInlinePiece::NoteReference { .. }))
    );
    assert_eq!(tc, vec![("Topic".to_owned(), 2, Some("C".to_owned()))]);
    assert_eq!(
        xe.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
        vec!["IndexEntry"]
    );
}

#[test]
fn datetime_formatting_covers_all_months_12h_clock_and_case_insensitive_tokens() {
    use super::{FieldDateTime, format_datetime};
    use crate::field_switches::{hour_12, month_full_name, month_short_name, slice_matches_ci};

    let expected_short = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let expected_full = [
        "January",
        "February",
        "March",
        "April",
        "May",
        "June",
        "July",
        "August",
        "September",
        "October",
        "November",
        "December",
    ];
    for (idx, m) in (1u8..=12).enumerate() {
        assert_eq!(month_short_name(m), expected_short[idx]);
        assert_eq!(month_full_name(m), expected_full[idx]);
    }
    assert_eq!(month_short_name(0), "");
    assert_eq!(month_short_name(13), "");
    assert_eq!(month_full_name(0), "");
    assert_eq!(month_full_name(13), "");

    assert_eq!(hour_12(0), 12);
    assert_eq!(hour_12(12), 12);
    assert_eq!(hour_12(13), 1);
    assert_eq!(hour_12(23), 11);

    assert!(!slice_matches_ci(&['a', 'm'], "am/pm"));
    assert!(slice_matches_ci(&['A', 'm', '/', 'p', 'M'], "am/pm"));
    assert!(!slice_matches_ci(&['x', 'm', '/', 'p', 'm'], "am/pm"));

    let am_dt = FieldDateTime {
        year: 2025,
        month: 3,
        day: 4,
        hour: 0,
        minute: 5,
        second: 6,
    };
    assert_eq!(
        format_datetime(
            am_dt,
            "yyyy-yy MMMM MMM MM M dd d 'at' HH H hh h mm m ss s AM/PM am/pm z"
        ),
        "2025-25 March Mar 03 3 04 4 at 00 0 12 12 05 5 06 6 AM am z"
    );

    let pm_dt = FieldDateTime {
        year: 2025,
        month: 11,
        day: 24,
        hour: 15,
        minute: 9,
        second: 8,
    };
    assert_eq!(
        format_datetime(pm_dt, "yyyy-MM-dd hh:mm:ss AM/PM / am/pm"),
        "2025-11-24 03:09:08 PM / pm"
    );
}

#[test]
fn alphabetical_index_groups_subentries_collapses_ranges_and_formats_cross_refs() {
    use super::{IndexSpec, build_alphabetical_index_entries};
    use crate::model::CollectedIndexEntry;

    let entries = vec![
        CollectedIndexEntry {
            text: "42".to_owned(),
            main_entry: "42".to_owned(),
            sub_entry: None,
            sub_sub_entry: None,
            cross_ref_text: None,
            range_bookmark: None,
            bold_page: false,
            italic_page: false,
            entry_type: None,
            page_index: 0,
            page_number: "1".to_owned(),
            paragraph_id: NodeId(1),
        },
        CollectedIndexEntry {
            text: "Animals:Cats:Siamese".to_owned(),
            main_entry: "Animals".to_owned(),
            sub_entry: Some("Cats".to_owned()),
            sub_sub_entry: Some("Siamese".to_owned()),
            cross_ref_text: None,
            range_bookmark: None,
            bold_page: false,
            italic_page: false,
            entry_type: None,
            page_index: 2,
            page_number: "3".to_owned(),
            paragraph_id: NodeId(2),
        },
        CollectedIndexEntry {
            text: "Animals:Cats:Siamese".to_owned(),
            main_entry: "Animals".to_owned(),
            sub_entry: Some("Cats".to_owned()),
            sub_sub_entry: Some("Siamese".to_owned()),
            cross_ref_text: None,
            range_bookmark: None,
            bold_page: false,
            italic_page: false,
            entry_type: None,
            page_index: 3,
            page_number: "4".to_owned(),
            paragraph_id: NodeId(3),
        },
        CollectedIndexEntry {
            text: "Animals:Cats:Siamese".to_owned(),
            main_entry: "Animals".to_owned(),
            sub_entry: Some("Cats".to_owned()),
            sub_sub_entry: Some("Siamese".to_owned()),
            cross_ref_text: None,
            range_bookmark: None,
            bold_page: false,
            italic_page: false,
            entry_type: None,
            page_index: 4,
            page_number: "5".to_owned(),
            paragraph_id: NodeId(4),
        },
        CollectedIndexEntry {
            text: "Animals:Cats:Siamese".to_owned(),
            main_entry: "Animals".to_owned(),
            sub_entry: Some("Cats".to_owned()),
            sub_sub_entry: Some("Siamese".to_owned()),
            cross_ref_text: None,
            range_bookmark: None,
            bold_page: false,
            italic_page: false,
            entry_type: None,
            page_index: 4,
            page_number: "5".to_owned(),
            paragraph_id: NodeId(5),
        },
        CollectedIndexEntry {
            text: "Animals:Dogs".to_owned(),
            main_entry: "Animals".to_owned(),
            sub_entry: Some("Dogs".to_owned()),
            sub_sub_entry: None,
            cross_ref_text: None,
            range_bookmark: Some("bm_dogs".to_owned()),
            bold_page: true,
            italic_page: true,
            entry_type: None,
            page_index: 6,
            page_number: "7".to_owned(),
            paragraph_id: NodeId(6),
        },
        CollectedIndexEntry {
            text: "Felines".to_owned(),
            main_entry: "Felines".to_owned(),
            sub_entry: None,
            sub_sub_entry: None,
            cross_ref_text: Some("See Animals:Cats".to_owned()),
            range_bookmark: None,
            bold_page: false,
            italic_page: false,
            entry_type: None,
            page_index: 1,
            page_number: "2".to_owned(),
            paragraph_id: NodeId(7),
        },
        CollectedIndexEntry {
            text: "OtherType".to_owned(),
            main_entry: "OtherType".to_owned(),
            sub_entry: None,
            sub_sub_entry: None,
            cross_ref_text: None,
            range_bookmark: None,
            bold_page: false,
            italic_page: false,
            entry_type: Some("chem".to_owned()),
            page_index: 0,
            page_number: "1".to_owned(),
            paragraph_id: NodeId(8),
        },
    ];

    let mut bookmarks = BTreeMap::new();
    bookmarks.insert(
        "bm_dogs".to_owned(),
        BookmarkPageLocation {
            name: "bm_dogs".to_owned(),
            part_id: PartId::new("word/document.xml").unwrap(),
            paragraph_id: NodeId(6),
            page_index: 6,
            display_page_number: "7".to_owned(),
            end_page_index: 8,
            end_display_page_number: "9".to_owned(),
            outline_level: None,
            text: "Dogs section".to_owned(),
        },
    );

    let spec = IndexSpec {
        columns: 2,
        heading_template: Some("A".to_owned()),
        separator: ", ".to_owned(),
        run_in: false,
        entry_type: None,
    };
    let groups = build_alphabetical_index_entries(&entries, &spec, &bookmarks);
    let headings: Vec<&str> = groups.iter().map(|g| g.heading.as_str()).collect();
    assert_eq!(headings, vec!["#", "A", "F"]);

    let a_group = &groups[1];
    assert_eq!(a_group.entries[0].text, "Animals");
    assert_eq!(a_group.entries[0].sub_entries.len(), 2);
    assert_eq!(a_group.entries[0].sub_entries[0].text, "Cats");
    assert_eq!(
        a_group.entries[0].sub_entries[0].sub_entries[0].pages_text,
        "3\u{2013}5"
    );
    assert_eq!(a_group.entries[0].sub_entries[1].pages_text, "7\u{2013}9");
    assert!(a_group.entries[0].sub_entries[1].bold_page);
    assert!(a_group.entries[0].sub_entries[1].italic_page);

    let f_group = &groups[2];
    assert_eq!(
        f_group.entries[0].cross_ref_text.as_deref(),
        Some("See Animals:Cats")
    );
}

#[test]
fn xe_escaped_colons_quotes_entry_type_filtering_and_index_spec_switches() {
    use super::{build_alphabetical_index_entries, format_index_paragraphs, parse_index_spec};
    use crate::model::CollectedIndexEntry;

    let parsed_xe = parse_field_instruction(
        r#"XE "Ratio\: \"A\"\\B:Sub\:1:Sub2:Ignored" \f "chem" \r "bm1" \b \i \t "See X""#,
    );
    assert_eq!(
        parsed_xe,
        FieldKind::Xe {
            text: r#"Ratio: "A"\B:Sub:1:Sub2:Ignored"#.to_owned(),
            main_entry: r#"Ratio: "A"\B"#.to_owned(),
            sub_entry: Some("Sub:1".to_owned()),
            sub_sub_entry: Some("Sub2:Ignored".to_owned()),
            cross_ref_text: Some("See X".to_owned()),
            range_bookmark: Some("bm1".to_owned()),
            bold_page: true,
            italic_page: true,
            entry_type: Some("chem".to_owned()),
        }
    );

    let spec =
        parse_index_spec(r#"INDEX \c "9" \h "a" \e "; " \r \f "chem""#).expect("valid INDEX spec");
    assert_eq!(spec.columns, 4);
    assert_eq!(spec.heading_template.as_deref(), Some("a"));
    assert_eq!(spec.separator, "; ");
    assert!(spec.run_in);
    assert_eq!(spec.entry_type.as_deref(), Some("chem"));

    let empty_hdr_spec =
        parse_index_spec(r#"INDEX \c "0" \h """#).expect("valid empty header spec");
    assert_eq!(empty_hdr_spec.columns, 1);
    assert_eq!(empty_hdr_spec.heading_template.as_deref(), Some(""));

    let entries = vec![
        CollectedIndexEntry {
            text: "Water:Boiling".to_owned(),
            main_entry: "Water".to_owned(),
            sub_entry: Some("Boiling".to_owned()),
            sub_sub_entry: None,
            cross_ref_text: None,
            range_bookmark: None,
            bold_page: false,
            italic_page: false,
            entry_type: Some("chem".to_owned()),
            page_index: 1,
            page_number: "2".to_owned(),
            paragraph_id: NodeId(1),
        },
        CollectedIndexEntry {
            text: "Water:Density".to_owned(),
            main_entry: "Water".to_owned(),
            sub_entry: Some("Density".to_owned()),
            sub_sub_entry: None,
            cross_ref_text: None,
            range_bookmark: None,
            bold_page: false,
            italic_page: false,
            entry_type: Some("chem".to_owned()),
            page_index: 4,
            page_number: "5".to_owned(),
            paragraph_id: NodeId(2),
        },
        CollectedIndexEntry {
            text: "Widget".to_owned(),
            main_entry: "Widget".to_owned(),
            sub_entry: None,
            sub_sub_entry: None,
            cross_ref_text: None,
            range_bookmark: None,
            bold_page: false,
            italic_page: false,
            entry_type: None,
            page_index: 0,
            page_number: "1".to_owned(),
            paragraph_id: NodeId(3),
        },
    ];

    let groups = build_alphabetical_index_entries(&entries, &spec, &BTreeMap::new());
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].entries.len(), 1);
    assert_eq!(groups[0].entries[0].text, "Water");

    let rendered = format_index_paragraphs(&groups, &spec);
    assert_eq!(rendered.len(), 2);
    assert_eq!(rendered[0].text, "w");
    assert!(rendered[0].is_heading);
    assert_eq!(rendered[1].style_id, "Index1");
    assert_eq!(rendered[1].text, "Water; Boiling; 2; Density; 5");
}

#[test]
fn citation_and_bibliography_field_parsing_and_evaluation() {
    use super::{FieldKind, parse_field_instruction};
    use rocx_contracts::CitationStyle;
    use rocx_store::{BibAuthor, BibSource, BibSourceType, BibliographyStore};

    assert_eq!(
        parse_field_instruction(r#"CITATION Knuth97 \l 1033 \p "12-15" \n \y"#),
        FieldKind::Citation {
            tag: "Knuth97".to_owned(),
            pages: Some("12-15".to_owned()),
            suppress_author: true,
            suppress_year: true,
            suppress_title: false,
        }
    );
    assert_eq!(
        parse_field_instruction("BIBLIOGRAPHY"),
        FieldKind::Bibliography
    );

    let mut bib = BibliographyStore {
        selected_style: CitationStyle::Ieee,
        sources: BTreeMap::new(),
    };
    bib.sources.insert(
        "Beta20".to_owned(),
        BibSource {
            tag: "Beta20".to_owned(),
            source_type: BibSourceType::Book,
            title: "Beta Book".to_owned(),
            authors: vec![BibAuthor {
                first: "Bob".to_owned(),
                middle: String::new(),
                last: "Beta".to_owned(),
                corporate: None,
            }],
            year: "2020".to_owned(),
            publisher: "Press".to_owned(),
            city: String::new(),
            journal_name: String::new(),
            volume: String::new(),
            issue: String::new(),
            pages: String::new(),
            url: String::new(),
            doi: String::new(),
            access_date: String::new(),
        },
    );
    bib.sources.insert(
        "Alpha19".to_owned(),
        BibSource {
            tag: "Alpha19".to_owned(),
            source_type: BibSourceType::JournalArticle,
            title: "Alpha Paper".to_owned(),
            authors: vec![BibAuthor {
                first: "Ada".to_owned(),
                middle: String::new(),
                last: "Alpha".to_owned(),
                corporate: None,
            }],
            year: "2019".to_owned(),
            publisher: String::new(),
            city: String::new(),
            journal_name: "J. Computing".to_owned(),
            volume: "1".to_owned(),
            issue: "2".to_owned(),
            pages: "3-9".to_owned(),
            url: String::new(),
            doi: String::new(),
            access_date: String::new(),
        },
    );

    let meta = PackageMetadata::default();
    let settlement = FieldSettlementState {
        cited_tags: vec!["Beta20".to_owned(), "Alpha19".to_owned()],
        ..FieldSettlementState::default()
    };
    let page_info = ParagraphPageInfo {
        page_index: 0,
        display_page_number: 1,
        formatted_page_number: "1".to_owned(),
        section_index: 0,
        section_page_count: 1,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    };
    let overrides = BTreeMap::new();
    let aliases = BTreeMap::new();
    let mut seq = BTreeMap::new();
    let mut tc = Vec::new();
    let mut xe = Vec::new();
    let mut seq_entries = Vec::new();
    let mut citation_tags = Vec::new();
    let mut runtime = FieldEvalRuntime::default();
    let walked = WalkedParagraph {
        tokens: vec![
            InlineToken::FldSimple {
                instr: r#"CITATION Alpha19 \l 1033 \p "42""#.to_owned(),
                cached_tokens: vec![],
                utf16_start: 0,
                cached_utf16_len: 0,
                style: ResolvedRunStyle::default(),
                hyperlink: None,
                node_id: NodeId(11),
                revision_decoration: None,
            },
            InlineToken::FldSimple {
                instr: "CITATION Beta20 \\l 1033".to_owned(),
                cached_tokens: vec![],
                utf16_start: 0,
                cached_utf16_len: 0,
                style: ResolvedRunStyle::default(),
                hyperlink: None,
                node_id: NodeId(12),
                revision_decoration: None,
            },
        ],
        total_utf16_len: 0,
        ..WalkedParagraph::default()
    };
    let mut ctx = FieldEvalCtx {
        metadata: &meta,
        settlement: &settlement,
        page_info: &page_info,
        current_paragraph_id: None,
        document_filename: None,
        reference_datetime: None,
        field_overrides: &overrides,
        style_aliases: &aliases,
        is_pass_two: true,
        seq_counters: &mut seq,
        extra_tc_entries: &mut tc,
        extra_xe_entries: &mut xe,
        extra_seq_entries: &mut seq_entries,
        table_formula_results: None,
        bibliography: Some(&bib),
        extra_citation_tags: &mut citation_tags,
        user_identity: None,
        user_address: None,
        package_byte_size: None,
        current_outline_level: None,
        mail_merge_preview: None,
        runtime: &mut runtime,
    };
    let pieces = resolve_paragraph_tokens(&walked, &mut ctx);
    let texts: Vec<&str> = pieces
        .iter()
        .filter_map(|p| match p {
            ResolvedInlinePiece::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["[2, p. 42]", "[1]"]);
    assert_eq!(citation_tags, vec!["Alpha19", "Beta20"]);
}

#[test]
fn pageref_formatted_branch_honors_settled_display_page_number_over_physical_index() {
    let mut settlement = FieldSettlementState {
        total_pages: 6,
        ..FieldSettlementState::default()
    };
    let target_pid = NodeId(77);
    settlement.bookmarks.insert(
        "TargetBM".to_owned(),
        BookmarkPageLocation {
            name: "TargetBM".to_owned(),
            part_id: PartId::new("word/document.xml").unwrap(),
            paragraph_id: target_pid,
            page_index: 0,
            display_page_number: "iv".to_owned(),
            end_page_index: 0,
            end_display_page_number: "iv".to_owned(),
            outline_level: None,
            text: "Start".to_owned(),
        },
    );
    settlement.paragraph_pages.insert(
        target_pid,
        ParagraphPageInfo {
            page_index: 0,
            display_page_number: 4,
            formatted_page_number: "iv".to_owned(),
            section_index: 0,
            section_page_count: 3,
            page_number_format: NumberFormat::LowerRoman,
            chapter_prefix: None,
        },
    );
    let meta = PackageMetadata::default();
    let page_info = ParagraphPageInfo {
        page_index: 0,
        display_page_number: 4,
        formatted_page_number: "iv".to_owned(),
        section_index: 0,
        section_page_count: 3,
        page_number_format: NumberFormat::LowerRoman,
        chapter_prefix: None,
    };
    let overrides = BTreeMap::new();
    let aliases = BTreeMap::new();
    let mut seq = BTreeMap::new();
    let mut tc = Vec::new();
    let mut xe = Vec::new();
    let mut seq_entries = Vec::new();
    let mut citation_tags = Vec::new();
    let mut runtime = FieldEvalRuntime::default();
    let walked = WalkedParagraph {
        tokens: vec![InlineToken::FldSimple {
            instr: "PAGEREF TargetBM \\* Roman".to_owned(),
            cached_tokens: vec![],
            utf16_start: 0,
            cached_utf16_len: 0,
            style: ResolvedRunStyle::default(),
            hyperlink: None,
            node_id: NodeId(89),
            revision_decoration: None,
        }],
        total_utf16_len: 0,
        ..WalkedParagraph::default()
    };
    let mut ctx = FieldEvalCtx {
        metadata: &meta,
        settlement: &settlement,
        page_info: &page_info,
        current_paragraph_id: None,
        document_filename: None,
        reference_datetime: None,
        field_overrides: &overrides,
        style_aliases: &aliases,
        is_pass_two: true,
        seq_counters: &mut seq,
        extra_tc_entries: &mut tc,
        extra_xe_entries: &mut xe,
        extra_seq_entries: &mut seq_entries,
        table_formula_results: None,
        bibliography: None,
        extra_citation_tags: &mut citation_tags,
        user_identity: None,
        user_address: None,
        package_byte_size: None,
        current_outline_level: None,
        mail_merge_preview: None,
        runtime: &mut runtime,
    };
    let pieces = resolve_paragraph_tokens(&walked, &mut ctx);
    let rendered: String = pieces
        .iter()
        .filter_map(|p| match p {
            ResolvedInlinePiece::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(rendered, "IV");
}

fn eval_single_walked(
    tokens: Vec<InlineToken>,
    meta: &PackageMetadata,
    settlement: &FieldSettlementState,
    runtime: &mut FieldEvalRuntime,
    options: &crate::line_break::LayoutOptions<'_>,
    package_byte_size: Option<u64>,
    outline_level: Option<u8>,
) -> Vec<ResolvedInlinePiece> {
    let aliases = BTreeMap::new();
    let mut seq = BTreeMap::new();
    let mut tc = Vec::new();
    let mut xe = Vec::new();
    let mut seq_entries = Vec::new();
    let mut cite_tags = Vec::new();
    let page_info = ParagraphPageInfo {
        page_index: 0,
        display_page_number: 1,
        formatted_page_number: "1".to_owned(),
        section_index: 0,
        section_page_count: 1,
        page_number_format: NumberFormat::Decimal,
        chapter_prefix: None,
    };
    let walked = WalkedParagraph {
        tokens,
        total_utf16_len: 0,
        ..WalkedParagraph::default()
    };
    let mut ctx = FieldEvalCtx {
        metadata: meta,
        settlement,
        page_info: &page_info,
        current_paragraph_id: Some(NodeId(1)),
        document_filename: options.document_filename,
        reference_datetime: options.reference_datetime,
        field_overrides: &options.field_overrides,
        style_aliases: &aliases,
        is_pass_two: true,
        seq_counters: &mut seq,
        extra_tc_entries: &mut tc,
        extra_xe_entries: &mut xe,
        extra_seq_entries: &mut seq_entries,
        table_formula_results: None,
        bibliography: None,
        extra_citation_tags: &mut cite_tags,
        user_identity: options.user_identity,
        user_address: options.user_address,
        package_byte_size,
        current_outline_level: outline_level,
        mail_merge_preview: options.mail_merge_preview,
        runtime,
    };
    resolve_paragraph_tokens(&walked, &mut ctx)
}

fn pieces_plain_text(pieces: &[ResolvedInlinePiece]) -> String {
    pieces
        .iter()
        .filter_map(|p| match p {
            ResolvedInlinePiece::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn fld_simple(instr: &str, id: u64) -> InlineToken {
    InlineToken::FldSimple {
        instr: instr.to_owned(),
        cached_tokens: vec![],
        utf16_start: 0,
        cached_utf16_len: 0,
        style: ResolvedRunStyle::default(),
        hyperlink: None,
        node_id: NodeId(id),
        revision_decoration: None,
    }
}

#[test]
fn dates_edittime_revnum_filesize_template_docvariable_and_user_identity() {
    use rocx_contracts::{AuthorIdentity, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use super::FieldDateTime;

    let core_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
    xmlns:dcterms="http://purl.org/dc/terms/">
  <dcterms:created>2023-05-10T09:15:30Z</dcterms:created>
  <dcterms:modified>2024-11-20T18:45:00Z</dcterms:modified>
  <cp:lastPrinted>2024-12-01T08:05:00Z</cp:lastPrinted>
  <cp:revision>17</cp:revision>
</cp:coreProperties>"#;
    let app_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties">
  <TotalTime>42</TotalTime>
</Properties>"#;
    let settings_xml = format!(
        r#"<w:settings xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <w:attachedTemplate r:id="rIdTpl"/>
  <w:docVars>
    <w:docVar w:name="ProjectCode" w:val="RCX-51"/>
  </w:docVars>
</w:settings>"#
    );
    let doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p/></w:body></w:document>"#);
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="{OPC_RELS_NS}">
  <Relationship Id="rIdTpl" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate" Target="file:///C:/Templates/LegalBrief.dotx" TargetMode="External"/>
</Relationships>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip_bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        (
            "word/_rels/settings.xml.rels".to_owned(),
            settings_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("docProps/core.xml".to_owned(), core_xml.as_bytes()),
        ("docProps/app.xml".to_owned(), app_xml.as_bytes()),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip_bytes, &ResourceLimits::DEFAULT).expect("pkg");

    let meta = PackageMetadata::from_package(&pkg);
    let settlement = FieldSettlementState::default();
    let mut rt = FieldEvalRuntime::default();
    let uid = AuthorIdentity {
        name: "Ada Lovelace".to_owned(),
        initials: "AL".to_owned(),
    };
    let opts = crate::line_break::LayoutOptions {
        reference_datetime: Some(FieldDateTime {
            year: 2020,
            month: 1,
            day: 2,
            hour: 3,
            minute: 4,
            second: 5,
        }),
        user_identity: Some(&uid),
        user_address: Some("10 Fleet Street"),
        ..Default::default()
    };

    let run = |instr: &str, rt: &mut FieldEvalRuntime, o: &crate::line_break::LayoutOptions<'_>| {
        pieces_plain_text(&eval_single_walked(
            vec![fld_simple(instr, 10)],
            &meta,
            &settlement,
            rt,
            o,
            Some(2097152),
            None,
        ))
    };

    assert_eq!(
        run("CREATEDATE \\@ \"yyyy-MM-dd\"", &mut rt, &opts),
        "2023-05-10"
    );
    assert_eq!(
        run("SAVEDATE \\@ \"yyyy-MM-dd HH:mm\"", &mut rt, &opts),
        "2024-11-20 18:45"
    );
    assert_eq!(
        run("PRINTDATE \\@ \"dddd MMM d\"", &mut rt, &opts),
        "Sunday Dec 1"
    );
    assert_eq!(run("EDITTIME", &mut rt, &opts), "42");
    assert_eq!(run("REVNUM", &mut rt, &opts), "17");
    assert_eq!(run("FILESIZE", &mut rt, &opts), "2097152");
    assert_eq!(run("FILESIZE \\k", &mut rt, &opts), "2048");
    assert_eq!(run("FILESIZE \\m \\# \"0.0\"", &mut rt, &opts), "2.0");
    assert_eq!(run("TEMPLATE", &mut rt, &opts), "LegalBrief.dotx");
    assert_eq!(
        run("TEMPLATE \\p", &mut rt, &opts),
        "C:/Templates/LegalBrief.dotx"
    );
    assert_eq!(
        run("DOCVARIABLE projectcode \\* Lower", &mut rt, &opts),
        "rcx-51"
    );
    assert_eq!(run("USERNAME", &mut rt, &opts), "Ada Lovelace");
    assert_eq!(run("USERINITIALS", &mut rt, &opts), "AL");
    assert_eq!(run("USERADDRESS", &mut rt, &opts), "10 Fleet Street");

    // Fallback when metadata/options absent.
    let empty_meta = PackageMetadata::default();
    let empty_opts = crate::line_break::LayoutOptions {
        reference_datetime: opts.reference_datetime,
        ..Default::default()
    };
    let mut rt2 = FieldEvalRuntime::default();
    assert_eq!(
        pieces_plain_text(&eval_single_walked(
            vec![
                fld_simple("CREATEDATE \\@ \"yyyy\"", 11),
                fld_simple("PRINTDATE", 12),
                fld_simple("TEMPLATE", 13),
                fld_simple("USERNAME", 14),
                fld_simple("USERINITIALS", 15),
                fld_simple("USERADDRESS", 16),
            ],
            &empty_meta,
            &settlement,
            &mut rt2,
            &empty_opts,
            None,
            None,
        )),
        "2020Normal.dotmUserU"
    );
}

#[test]
fn if_compare_set_quote_lazy_branch_and_depth_limit() {
    let meta = PackageMetadata::default();
    let settlement = FieldSettlementState::default();
    let opts = crate::line_break::LayoutOptions::default();

    // All 8 comparison operators + wildcards + lazy SET branch (untaken branch MUST NOT run).
    let mut tokens = vec![
        fld_simple("IF 10 > 2 \"gt\" \"le\"", 1),
        fld_simple("IF 2 >= 2 \"ge\" \"lt\"", 2),
        fld_simple("IF 1 < 2 \"lt\" \"ge\"", 3),
        fld_simple("IF 3 <= 3 \"le\" \"gt\"", 4),
        fld_simple("IF \"alpha\" = \"ALPHA\" \"eq\" \"ne\"", 5),
        fld_simple("IF \"alpha\" = \"alpha\" \"eq\" \"ne\"", 30),
        fld_simple("IF \"alpha\" == \"alpha\" \"ee\" \"ne\"", 6),
        fld_simple("IF \"a\" <> \"b\" \"neq\" \"eq\"", 7),
        fld_simple("IF 5 != 6 \"ne2\" \"eq\"", 8),
        fld_simple("IF \"Rocx-51\" = \"Rocx-*\" \"wild\" \"no\"", 9),
        fld_simple("IF \"cat\" = \"c?t\" \"q\" \"no\"", 10),
        fld_simple("COMPARE 42 >= 42", 11),
        fld_simple("COMPARE 1 = 2", 12),
        fld_simple("QUOTE \"hi\" \\* Upper", 13),
    ];
    // Complex IF with SET in untaken false branch vs taken true branch:
    // IF 1 = 1 { SET Chosen "Yes" } { SET Skipped "No" }
    tokens.extend([
        InlineToken::FldChar {
            kind: FldCharKind::Begin,
            style: ResolvedRunStyle::default(),
            node_id: NodeId(20),
            utf16_offset: 0,
            legacy_form: None,
        },
        InlineToken::InstrText {
            text: "IF 1 = 1 \"".to_owned(),
            style: ResolvedRunStyle::default(),
        },
        fld_simple("SET Chosen \"Yes\"", 22),
        InlineToken::InstrText {
            text: "\" \"".to_owned(),
            style: ResolvedRunStyle::default(),
        },
        fld_simple("SET Skipped \"No\"", 24),
        InlineToken::InstrText {
            text: "\"".to_owned(),
            style: ResolvedRunStyle::default(),
        },
        InlineToken::FldChar {
            kind: FldCharKind::Separate,
            style: ResolvedRunStyle::default(),
            node_id: NodeId(26),
            utf16_offset: 0,
            legacy_form: None,
        },
        InlineToken::FldChar {
            kind: FldCharKind::End,
            style: ResolvedRunStyle::default(),
            node_id: NodeId(27),
            utf16_offset: 0,
            legacy_form: None,
        },
        fld_simple("REF Chosen", 28),
        fld_simple("REF Skipped", 29),
    ]);

    let mut rt = FieldEvalRuntime::default();
    let pieces = eval_single_walked(tokens, &meta, &settlement, &mut rt, &opts, None, None);
    assert_eq!(
        pieces_plain_text(&pieces),
        "gtgeltleneeqeeneqne2wildq10HIYes"
    );
    assert_eq!(
        rt.set_variables.get("Chosen").map(String::as_str),
        Some("Yes")
    );
    assert!(!rt.set_variables.contains_key("Skipped") && !rt.set_variables.contains_key("skipped"));

    // Compact IF forms without spaces around '=' MUST stay lazy (untaken branch SET never runs)
    // and IF ... \* CHARFORMAT must style bare subfield results.
    let mut cf_instr = ResolvedRunStyle::default();
    cf_instr.font_size_pt = 22.0;
    let compact_tokens = vec![
        InlineToken::FldChar {
            kind: FldCharKind::Begin,
            style: ResolvedRunStyle::default(),
            node_id: NodeId(31),
            utf16_offset: 0,
            legacy_form: None,
        },
        InlineToken::InstrText {
            text: "IF ".to_owned(),
            style: ResolvedRunStyle::default(),
        },
        fld_simple("QUOTE \"1\"", 32),
        InlineToken::InstrText {
            text: "=1 ".to_owned(),
            style: ResolvedRunStyle::default(),
        },
        fld_simple("SET LazyHit \"Hit\"", 33),
        InlineToken::InstrText {
            text: " ".to_owned(),
            style: ResolvedRunStyle::default(),
        },
        fld_simple("SET LazyMiss \"Miss\"", 34),
        InlineToken::FldChar {
            kind: FldCharKind::Separate,
            style: ResolvedRunStyle::default(),
            node_id: NodeId(35),
            utf16_offset: 0,
            legacy_form: None,
        },
        InlineToken::FldChar {
            kind: FldCharKind::End,
            style: ResolvedRunStyle::default(),
            node_id: NodeId(36),
            utf16_offset: 0,
            legacy_form: None,
        },
        InlineToken::FldChar {
            kind: FldCharKind::Begin,
            style: cf_instr.clone(),
            node_id: NodeId(37),
            utf16_offset: 0,
            legacy_form: None,
        },
        InlineToken::InstrText {
            text: "IF ".to_owned(),
            style: cf_instr.clone(),
        },
        fld_simple("QUOTE \"1\"", 38),
        InlineToken::InstrText {
            text: "=\"1\" ".to_owned(),
            style: cf_instr.clone(),
        },
        fld_simple("REF LazyHit", 39),
        InlineToken::InstrText {
            text: " ".to_owned(),
            style: cf_instr.clone(),
        },
        fld_simple("SET LazyMiss2 \"Miss2\"", 40),
        InlineToken::InstrText {
            text: " \\* CHARFORMAT".to_owned(),
            style: cf_instr.clone(),
        },
        InlineToken::FldChar {
            kind: FldCharKind::Separate,
            style: cf_instr.clone(),
            node_id: NodeId(41),
            utf16_offset: 0,
            legacy_form: None,
        },
        InlineToken::FldChar {
            kind: FldCharKind::End,
            style: cf_instr,
            node_id: NodeId(42),
            utf16_offset: 0,
            legacy_form: None,
        },
    ];
    let mut rt_compact = FieldEvalRuntime::default();
    let compact_pieces = eval_single_walked(
        compact_tokens,
        &meta,
        &settlement,
        &mut rt_compact,
        &opts,
        None,
        None,
    );
    assert_eq!(pieces_plain_text(&compact_pieces), "Hit");
    assert!(rt_compact.set_variables.contains_key("LazyHit"));
    assert!(!rt_compact.set_variables.contains_key("LazyMiss"));
    assert!(!rt_compact.set_variables.contains_key("LazyMiss2"));
    assert!(matches!(
        compact_pieces.iter().find(|p| matches!(p, ResolvedInlinePiece::Text { text, .. } if text == "Hit")),
        Some(ResolvedInlinePiece::Text { style, .. }) if (style.font_size_pt - 22.0).abs() < 0.01
    ));

    // Nested complex fields bounded at MAX_FIELD_EXPANSION_DEPTH (16).
    let mut deep_tokens = Vec::new();
    for i in 0..=MAX_FIELD_EXPANSION_DEPTH + 1 {
        deep_tokens.push(InlineToken::FldChar {
            kind: FldCharKind::Begin,
            style: ResolvedRunStyle::default(),
            node_id: NodeId(100 + i as u64),
            utf16_offset: 0,
            legacy_form: None,
        });
        deep_tokens.push(InlineToken::InstrText {
            text: "QUOTE \"".to_owned(),
            style: ResolvedRunStyle::default(),
        });
    }
    deep_tokens.push(InlineToken::InstrText {
        text: "deep".to_owned(),
        style: ResolvedRunStyle::default(),
    });
    for i in 0..=MAX_FIELD_EXPANSION_DEPTH + 1 {
        deep_tokens.push(InlineToken::InstrText {
            text: "\"".to_owned(),
            style: ResolvedRunStyle::default(),
        });
        deep_tokens.push(InlineToken::FldChar {
            kind: FldCharKind::End,
            style: ResolvedRunStyle::default(),
            node_id: NodeId(500 + i as u64),
            utf16_offset: 0,
            legacy_form: None,
        });
    }
    let mut rt_deep = FieldEvalRuntime::default();
    let deep_pieces = eval_single_walked(
        deep_tokens,
        &meta,
        &settlement,
        &mut rt_deep,
        &opts,
        None,
        None,
    );
    // Should not panic and outer levels bound gracefully.
    let _ = pieces_plain_text(&deep_pieces);
}

#[test]
fn listnum_autonum_symbol_and_charformat_vs_mergeformat() {
    let meta = PackageMetadata::default();
    let settlement = FieldSettlementState::default();
    let opts = crate::line_break::LayoutOptions::default();
    let mut rt = FieldEvalRuntime::default();

    let tokens = vec![
        fld_simple("LISTNUM NumberDefault \\l 1", 1),
        fld_simple("LISTNUM NumberDefault \\l 2", 2),
        fld_simple("LISTNUM NumberDefault \\l 1 \\s 5", 3),
        fld_simple("LISTNUM LegalDefault \\l 2", 4),
        fld_simple("AUTONUM", 5),
        fld_simple("AUTONUMLGL", 6),
        fld_simple("AUTONUMOUT", 7),
        fld_simple("SYMBOL 97 \\f \"Symbol\" \\s 14", 8),
    ];
    let pieces = eval_single_walked(tokens, &meta, &settlement, &mut rt, &opts, None, Some(2));
    assert_eq!(pieces_plain_text(&pieces), "1)a)5)1.1.1.1.1.B.α");
    assert!(
        matches!(pieces.last(), Some(ResolvedInlinePiece::Text { style, .. }) if (style.font_size_pt - 14.0).abs() < 0.01)
    );

    // CHARFORMAT vs MERGEFORMAT style preservation.
    let mut instr_style = ResolvedRunStyle::default();
    instr_style.font_size_pt = 18.0;
    let mut cached_style = ResolvedRunStyle::default();
    cached_style.font_size_pt = 9.0;

    let cf_tokens = vec![
        InlineToken::FldChar {
            kind: FldCharKind::Begin,
            style: instr_style.clone(),
            node_id: NodeId(10),
            utf16_offset: 0,
            legacy_form: None,
        },
        InlineToken::InstrText {
            text: "QUOTE \"abc\" \\* CHARFORMAT".to_owned(),
            style: instr_style.clone(),
        },
        InlineToken::FldChar {
            kind: FldCharKind::Separate,
            style: instr_style.clone(),
            node_id: NodeId(12),
            utf16_offset: 0,
            legacy_form: None,
        },
        InlineToken::Text {
            text: "old".to_owned(),
            style: cached_style.clone(),
            node_id: NodeId(13),
            utf16_start: 0,
            utf16_len: 3,
            hyperlink: None,
            vanish: false,
            bidi_dir: None,
            revision_decoration: None,
        },
        InlineToken::FldChar {
            kind: FldCharKind::End,
            style: instr_style.clone(),
            node_id: NodeId(14),
            utf16_offset: 0,
            legacy_form: None,
        },
    ];
    let cf_pieces = eval_single_walked(cf_tokens, &meta, &settlement, &mut rt, &opts, None, None);
    assert!(
        matches!(cf_pieces.first(), Some(ResolvedInlinePiece::Text { style, .. }) if (style.font_size_pt - 18.0).abs() < 0.01)
    );

    let mf_tokens = vec![
        InlineToken::FldChar {
            kind: FldCharKind::Begin,
            style: instr_style.clone(),
            node_id: NodeId(20),
            utf16_offset: 0,
            legacy_form: None,
        },
        InlineToken::InstrText {
            text: "QUOTE \"abc\" \\* MERGEFORMAT".to_owned(),
            style: instr_style.clone(),
        },
        InlineToken::FldChar {
            kind: FldCharKind::Separate,
            style: instr_style.clone(),
            node_id: NodeId(22),
            utf16_offset: 0,
            legacy_form: None,
        },
        InlineToken::Text {
            text: "old".to_owned(),
            style: cached_style,
            node_id: NodeId(23),
            utf16_start: 0,
            utf16_len: 3,
            hyperlink: None,
            vanish: false,
            bidi_dir: None,
            revision_decoration: None,
        },
        InlineToken::FldChar {
            kind: FldCharKind::End,
            style: instr_style,
            node_id: NodeId(24),
            utf16_offset: 0,
            legacy_form: None,
        },
    ];
    let mf_pieces = eval_single_walked(mf_tokens, &meta, &settlement, &mut rt, &opts, None, None);
    assert!(
        matches!(mf_pieces.first(), Some(ResolvedInlinePiece::Text { style, .. }) if (style.font_size_pt - 9.0).abs() < 0.01)
    );
}

#[test]
fn full_layout_end_to_end_numwords_toa_eq_barcode_filesize_and_disallowed_fields() {
    use rocx_store::WML_NS;

    use super::DISALLOWED_FIELD_KEYWORDS;
    use crate::line_break::{LayoutOptions, layout_document_full};
    use crate::model::{BlockBox, InlineSpacerKind};

    let mut ta_pages = String::new();
    for p in 1..=5 {
        ta_pages.push_str(&format!(
                r#"<w:p><w:r><w:t>Case ref {p}</w:t></w:r><w:fldSimple w:instr='TA \l "Marbury v. Madison" \s "Marbury" \c 1 \b'/><w:r><w:br w:type="page"/></w:r></w:p>"#
            ));
    }
    let blocked_flds: String = DISALLOWED_FIELD_KEYWORDS
        .iter()
        .map(|kw| format!(r#"<w:fldSimple w:instr="{kw} bad_payload"/>"#))
        .collect();

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:r><w:t xml:space="preserve">Words: </w:t></w:r><w:fldSimple w:instr="NUMWORDS"/><w:r><w:t xml:space="preserve"> Chars: </w:t></w:r><w:fldSimple w:instr="NUMCHARS"/></w:p>
    <w:p><w:r><w:t xml:space="preserve">Bytes: </w:t></w:r><w:fldSimple w:instr="FILESIZE"/></w:p>
    <w:p><w:fldSimple w:instr="TOA \c 1 \h \p"/></w:p>
    <w:p><w:fldSimple w:instr="EQ \f(1,2)"/></w:p>
    <w:p><w:fldSimple w:instr='DISPLAYBARCODE "https://rocx.example" QR \h 1440'/></w:p>
    <w:p><w:fldSimple w:instr='BARCODE "123456" CODE128 \t'/></w:p>
    <w:p>{blocked_flds}<w:r><w:t>SafeTail</w:t></w:r></w:p>
    {ta_pages}
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let expected_bytes = pkg.to_bytes().expect("pkg bytes").len();
    let measurer = crate::tests::bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("full layout");

    let mut all_synth_text = String::new();
    let mut math_boxes = 0usize;
    let mut barcode_drawings = 0usize;
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            for blk in col.blocks.iter() {
                if let BlockBox::Paragraph(p) = blk {
                    for line in p.lines.iter() {
                        for r in line.runs.iter() {
                            if let Some(s) = r.synthetic_text() {
                                all_synth_text.push_str(s);
                                all_synth_text.push(' ');
                            }
                        }
                        for sp in line.spacers.iter() {
                            match &sp.kind {
                                InlineSpacerKind::Equation(Some(_)) => math_boxes += 1,
                                InlineSpacerKind::InlineDrawing(Some(db))
                                    if !db.diagram_shapes.is_empty() =>
                                {
                                    barcode_drawings += 1;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
    }

    // Body text words: "Words:", "Chars:", "Bytes:", "<filesize>", "SafeTail", and 5x ("Case", "ref", "{p}") => 5 + 15 = 20 words.
    assert!(
        all_synth_text.contains("20"),
        "unexpected NUMWORDS in: {all_synth_text}"
    );
    assert!(
        all_synth_text.contains("70"),
        "unexpected NUMCHARS in: {all_synth_text}"
    );
    assert!(
        all_synth_text.contains(&expected_bytes.to_string()),
        "missing FILESIZE {expected_bytes} in: {all_synth_text}"
    );
    assert!(
        all_synth_text.contains("Cases"),
        "missing TOA category heading in: {all_synth_text}"
    );
    assert!(
        all_synth_text.contains("Marbury v. Madison"),
        "missing TOA entry in: {all_synth_text}"
    );
    assert!(
        all_synth_text.contains("passim"),
        "missing TOA passim in: {all_synth_text}"
    );
    assert!(
        !all_synth_text.contains("bad_payload"),
        "disallowed fields leaked into layout"
    );
    assert!(math_boxes >= 1, "expected EQ lowered to OMML MathBox");
    assert_eq!(
        barcode_drawings, 2,
        "expected DISPLAYBARCODE and BARCODE rendered as DrawingBox.diagram_shapes"
    );
}

#[test]
fn toa_formatting_switches_and_separator_layout() {
    use rocx_store::WML_NS;

    use crate::line_break::{LayoutOptions, layout_document_full};
    use crate::model::BlockBox;

    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc_toa_fmt = format!(
        r#"<w:document xmlns:w="{WML_NS}">
  <w:body>
    <w:p><w:fldSimple w:instr='TOA \c 1 \e ": "'/></w:p>
    <w:p><w:fldSimple w:instr='TOA \c 1 \f \e "; "'/></w:p>
    <w:p><w:r><w:t>Case</w:t></w:r><w:fldSimple w:instr='TA \l "Alpha v. Beta" \c 1 \b \i'/></w:p>
    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
  </w:body>
</w:document>"#
    );
    let pkg_toa = crate::tests::build_test_pkg(&doc_toa_fmt, &styles, &settings, None, None);
    let measurer = crate::tests::bundled_measurer();
    let layout_toa = layout_document_full(&pkg_toa, &measurer, None, &LayoutOptions::default())
        .expect("toa fmt layout");
    let page_one_runs: Vec<_> = layout_toa
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(p.lines.iter()),
            _ => None,
        })
        .flatten()
        .flat_map(|l| l.runs.iter())
        .filter(|r| r.synthetic_text() == Some("1"))
        .map(|r| (r.font_key, r.synthesis))
        .collect();
    let toa_synth: String = layout_toa
        .pages
        .iter()
        .flat_map(|p| p.columns.iter())
        .flat_map(|c| c.blocks.iter())
        .filter_map(|b| match b {
            BlockBox::Paragraph(p) => Some(p.lines.iter()),
            _ => None,
        })
        .flatten()
        .flat_map(|l| l.runs.iter())
        .filter_map(|r| r.synthetic_text())
        .collect();
    assert!(
        toa_synth.contains("Alpha v. Beta: 1"),
        "expected \\e ': ' separator in {toa_synth}"
    );
    assert!(
        toa_synth.contains("Alpha v. Beta; 1"),
        "expected \\e '; ' separator in {toa_synth}"
    );
    assert_eq!(page_one_runs.len(), 2, "expected 2 TOA page-number runs");
    assert_ne!(
        page_one_runs[0], page_one_runs[1],
        "TOA without \\f must carry distinct bold/italic styling vs TOA with \\f"
    );
}

#[test]
fn mail_merge_fields_evaluate_affixes_next_table_skipif_and_incremental_switch() {
    use super::MailMergePreviewData;
    use crate::incremental::{IncrementalLayoutCache, layout_document_incremental};
    use crate::line_break::{LayoutOptions, layout_document_full};
    use rocx_store::{MailMergeFieldMapData, ModelChange};
    use std::collections::BTreeMap;

    let mut r1 = BTreeMap::new();
    r1.insert("first_name".to_owned(), "Ada".to_owned());
    r1.insert("last_name".to_owned(), "Lovelace".to_owned());
    r1.insert("Address 1".to_owned(), "10 Downing St".to_owned());
    r1.insert("City".to_owned(), "London".to_owned());
    r1.insert("amount".to_owned(), "1250".to_owned());
    r1.insert("note".to_owned(), String::new());
    r1.insert("status".to_owned(), "Active".to_owned());

    let mut r2 = BTreeMap::new();
    r2.insert("first_name".to_owned(), "Grace".to_owned());
    r2.insert("last_name".to_owned(), "Hopper".to_owned());
    r2.insert("amount".to_owned(), "2500".to_owned());
    r2.insert("note".to_owned(), "VIP".to_owned());
    r2.insert("status".to_owned(), "Inactive".to_owned());

    let field_map = vec![
        MailMergeFieldMapData {
            canonical_name: Some("First Name".to_owned()),
            mapped_name: Some("first_name".to_owned()),
            ..Default::default()
        },
        MailMergeFieldMapData {
            canonical_name: Some("Last Name".to_owned()),
            mapped_name: Some("last_name".to_owned()),
            ..Default::default()
        },
    ];

    let body = r#"
          <w:p><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> SKIPIF </w:instrText></w:r><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText xml:space="preserve"> MERGEFIELD status </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r><w:r><w:instrText xml:space="preserve"> = &quot;Inactive&quot; </w:instrText></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
          <w:p><w:fldSimple w:instr="GREETINGLINE \e &quot;Dear Guest,&quot;"/></w:p>
          <w:p><w:fldSimple w:instr="ADDRESSBLOCK"/></w:p>
          <w:p><w:fldSimple w:instr="MERGEFIELD note \b &quot;[&quot; \f &quot;]&quot;"/><w:fldSimple w:instr="MERGEFIELD amount \# &quot;$#,##0&quot; \b &quot;Total: &quot;"/><w:r><w:t xml:space="preserve"> #</w:t></w:r><w:fldSimple w:instr="MERGEREC"/><w:r><w:t>/</w:t></w:r><w:fldSimple w:instr="MERGESEQ"/></w:p>
          <w:tbl><w:tr>
            <w:tc><w:p><w:fldSimple w:instr="MERGEFIELD &quot;First Name&quot; \m"/></w:p></w:tc>
            <w:tc><w:p><w:fldSimple w:instr="NEXT"/><w:fldSimple w:instr="MERGEFIELD first_name"/></w:p></w:tc>
          </w:tr></w:tbl>
        "#;
    let doc = format!(
        r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>{body}<w:sectPr/></w:body></w:document>"#
    );
    let styles = r#"<w:styles xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#;
    let settings =
        r#"<w:settings xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"/>"#;
    let pkg = crate::tests::build_test_pkg(&doc, styles, settings, None, None);
    let measurer = crate::tests::bundled_measurer();

    let p1 = MailMergePreviewData {
        record_number: 1,
        merge_seq: 1,
        records: vec![r1.clone(), r2.clone()],
        field_map: field_map.clone(),
    };
    let opts1 = LayoutOptions {
        mail_merge_preview: Some(&p1),
        ..LayoutOptions::default()
    };
    let mut cache = IncrementalLayoutCache::default();
    let l1 = layout_document_incremental(&pkg, &measurer, None, &opts1, &mut cache, None)
        .expect("layout record 1");
    assert!(!l1.mail_merge_skipped);
    let text1 = collect_all_layout_text(&l1);
    assert!(text1.contains("Dear Ada Lovelace,"), "got: {text1}");
    assert!(text1.contains("10 Downing St"), "ADDRESSBLOCK got: {text1}");
    assert!(!text1.contains("["), "empty note must suppress \\b/[");
    assert!(text1.contains("Total: $1,25011"), "got: {text1}");
    assert!(
        text1.contains("Ada") && text1.contains("Grace"),
        "NEXT table got: {text1}"
    );
    let addr_para = l1.pages[0].columns[0]
        .blocks
        .iter()
        .filter_map(|b| match b {
            crate::model::BlockBox::Paragraph(p) => Some(p),
            _ => None,
        })
        .nth(2)
        .expect("address block paragraph");
    assert_eq!(addr_para.lines.len(), 3, "ADDRESSBLOCK should span 3 lines");

    // Switch preview record to r2 (Inactive -> SKIPIF triggers)
    let p2 = MailMergePreviewData {
        record_number: 2,
        merge_seq: 2,
        records: vec![r2],
        field_map,
    };
    let opts2 = LayoutOptions {
        mail_merge_preview: Some(&p2),
        ..LayoutOptions::default()
    };
    let noop_change = ModelChange {
        from_revision: rocx_contracts::RevisionId(1),
        to_revision: rocx_contracts::RevisionId(1),
        origin: rocx_store::TransactionOrigin::Local,
        impact: rocx_store::ImpactClass::Global,
        dirty_nodes: Vec::new(),
        created_nodes: Vec::new(),
        deleted_nodes: Vec::new(),
        touched_parts: Vec::new(),
        story: None,
        selection: None,
    };
    let l2 = layout_document_incremental(
        &pkg,
        &measurer,
        None,
        &opts2,
        &mut cache,
        Some(&noop_change),
    )
    .expect("layout record 2");
    assert!(l2.mail_merge_skipped);
    let text2 = collect_all_layout_text(&l2);
    assert!(text2.contains("Dear Grace Hopper,"), "got: {text2}");
    assert!(text2.contains("[VIP]Total: $2,50022"), "got: {text2}");

    // Baseline LayoutOptions::default() preserves cached text without error
    let base = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("baseline default layout");
    assert!(!base.mail_merge_skipped);
}

fn collect_all_layout_text(layout: &crate::model::DocumentLayout) -> String {
    use crate::model::BlockBox;
    let mut out = String::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            for blk in col.blocks.iter() {
                match blk {
                    BlockBox::Paragraph(p) => {
                        for line in p.lines.iter() {
                            for r in line.runs.iter() {
                                if let Some(t) = r.synthetic_text() {
                                    out.push_str(t);
                                }
                            }
                        }
                        out.push('\n');
                    }
                    BlockBox::Table(tbl) => {
                        for row in tbl.rows.iter() {
                            for cell in row.cells.iter() {
                                for cb in cell.blocks.iter() {
                                    if let BlockBox::Paragraph(p) = cb {
                                        for line in p.lines.iter() {
                                            for r in line.runs.iter() {
                                                if let Some(t) = r.synthetic_text() {
                                                    out.push_str(t);
                                                }
                                            }
                                        }
                                        out.push('|');
                                    }
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    out
}
