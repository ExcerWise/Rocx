use super::*;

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
        parse_field_instruction(&"X".repeat(super::super::MAX_FIELD_INSTR_LEN + 1)),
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
    use super::super::{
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
fn empty_core_subject_clears_cached_field_placeholder_text() {
    use rocx_store::WML_NS;

    use crate::tests::{ExtraTestPart, build_test_pkg_extra};

    let core_xml = concat!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
        r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/">"#,
        r#"<dc:title></dc:title><dc:subject></dc:subject></cp:coreProperties>"#,
    );
    let doc = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{WML_NS}"><w:body><w:p/><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:styles xmlns:w="{WML_NS}"/>"#
    );
    let settings = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:settings xmlns:w="{WML_NS}"/>"#
    );
    let pkg = build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[ExtraTestPart {
            part_path: "docProps/core.xml",
            content_type: "application/vnd.openxmlformats-package.core-properties+xml",
            rel_id: "rId10",
            rel_type:
                "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties",
            target: "../docProps/core.xml",
            xml: core_xml,
        }],
    );
    let meta = PackageMetadata::from_package(&pkg);
    assert_eq!(meta.get_property("SUBJECT"), Some(""));
    assert_eq!(meta.get_property("TITLE"), Some(""));
    assert_eq!(meta.get_property("AUTHOR"), None);

    let style = ResolvedRunStyle::default();
    let cached_placeholder = vec![InlineToken::Text {
        node_id: NodeId(2),
        text: "Design Description".to_owned(),
        utf16_start: 0,
        utf16_len: 18,
        style: style.clone(),
        hyperlink: None,
        vanish: false,
        bidi_dir: None,
        revision_decoration: None,
    }];
    let settlement = FieldSettlementState::default();
    let opts = crate::line_break::LayoutOptions::default();
    let mut rt = FieldEvalRuntime::default();

    let subj_text = pieces_plain_text(&eval_single_walked(
        vec![InlineToken::FldSimple {
            node_id: NodeId(1),
            instr: " SUBJECT \\* MERGEFORMAT ".to_owned(),
            cached_tokens: cached_placeholder.clone(),
            utf16_start: 0,
            cached_utf16_len: 18,
            style: style.clone(),
            hyperlink: None,
            revision_decoration: None,
        }],
        &meta,
        &settlement,
        &mut rt,
        &opts,
        None,
        None,
    ));
    assert!(
        subj_text.is_empty(),
        "explicit empty <dc:subject/> must suppress cached placeholder, got `{subj_text}`"
    );

    let auth_text = pieces_plain_text(&eval_single_walked(
        vec![InlineToken::FldSimple {
            node_id: NodeId(3),
            instr: " AUTHOR ".to_owned(),
            cached_tokens: cached_placeholder,
            utf16_start: 0,
            cached_utf16_len: 18,
            style,
            hyperlink: None,
            revision_decoration: None,
        }],
        &meta,
        &settlement,
        &mut rt,
        &opts,
        None,
        None,
    ));
    assert_eq!(auth_text, "Design Description");
}

#[test]
fn cross_paragraph_toc_end_marker_preserves_following_heading_paragraph() {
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
            text: " TOC \\o \"1-3\" ".to_owned(),
            style: style.clone(),
        },
        InlineToken::FldChar {
            node_id: NodeId(2),
            kind: FldCharKind::Separate,
            utf16_offset: 0,
            legacy_form: None,
            style: style.clone(),
        },
        InlineToken::Text {
            node_id: NodeId(3),
            text: "Introduction".to_owned(),
            utf16_start: 0,
            utf16_len: 12,
            style: style.clone(),
            hyperlink: None,
            vanish: false,
            bidi_dir: None,
            revision_decoration: None,
        },
    ];
    let p1_heading = vec![
        InlineToken::FldChar {
            node_id: NodeId(4),
            kind: FldCharKind::End,
            utf16_offset: 0,
            legacy_form: None,
            style: style.clone(),
        },
        InlineToken::BookmarkStart {
            id: "0".to_owned(),
            name: "_Toc1".to_owned(),
            utf16_offset: 0,
        },
        InlineToken::Text {
            node_id: NodeId(5),
            text: "Introduction".to_owned(),
            utf16_start: 0,
            utf16_len: 12,
            style: style.clone(),
            hyperlink: None,
            vanish: false,
            bidi_dir: None,
            revision_decoration: None,
        },
    ];
    let regions = detect_toc_regions(&[&p0, &p1_heading]);
    assert_eq!(regions.len(), 1);
    assert_eq!(regions[0].start_para_idx, 0);
    assert_eq!(
        regions[0].end_para_idx, 0,
        "heading paragraph starting with TOC fldChar=end must not be swallowed into TOC region"
    );

    // Top-level token resolution must skip the unmatched closing fldChar=end and keep "Introduction".
    let settlement = FieldSettlementState::default();
    let meta = PackageMetadata::default();
    let opts = crate::line_break::LayoutOptions::default();
    let mut rt = FieldEvalRuntime::default();
    let text = pieces_plain_text(&eval_single_walked(
        p1_heading,
        &meta,
        &settlement,
        &mut rt,
        &opts,
        None,
        None,
    ));
    assert_eq!(text, "Introduction");

    // When the closing paragraph has no trailing body content, it stays inside the TOC region.
    let p1_end_only = vec![InlineToken::FldChar {
        node_id: NodeId(6),
        kind: FldCharKind::End,
        utf16_offset: 0,
        legacy_form: None,
        style,
    }];
    let regions_end_only = detect_toc_regions(&[&p0, &p1_end_only]);
    assert_eq!(regions_end_only.len(), 1);
    assert_eq!(regions_end_only[0].end_para_idx, 1);
}

#[test]
fn eq_field_preserve_switch_stripping_handles_multibyte_utf8_without_panic() {
    // Length crafted so `len - r"\* MERGEFORMAT".len()` lands inside a 3-byte Japanese char `'が'`.
    let multibyte = r#"EQ \o\ad(あいうえおかきくけこさしすせそたが,テスト) "#;
    assert!(matches!(
        parse_field_instruction(multibyte),
        FieldKind::Eq { .. }
    ));

    // When a trailing `\* MERGEFORMAT` or `\* CHARFORMAT` is actually present after multibyte UTF-8, strip it cleanly.
    let with_merge = r#"EQ \o(が,て) \* MERGEFORMAT"#;
    assert_eq!(
        parse_field_instruction(with_merge),
        parse_field_instruction(r#"EQ \o(が,て)"#)
    );
    let with_char = r#"EQ \f(あ,い) \* charformat"#;
    assert_eq!(
        parse_field_instruction(with_char),
        parse_field_instruction(r#"EQ \f(あ,い)"#)
    );
}
