use super::*;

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
    use super::super::{FieldDateTime, format_datetime};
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
    use super::super::{IndexSpec, build_alphabetical_index_entries};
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
    use super::super::{
        build_alphabetical_index_entries, format_index_paragraphs, parse_index_spec,
    };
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
    use super::super::{FieldKind, parse_field_instruction};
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
