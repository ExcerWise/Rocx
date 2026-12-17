use super::*;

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

#[test]
fn dates_edittime_revnum_filesize_template_docvariable_and_user_identity() {
    use rocx_contracts::{AuthorIdentity, ResourceLimits};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
        OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, write_zip_deterministic,
    };

    use super::super::FieldDateTime;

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

    use super::super::DISALLOWED_FIELD_KEYWORDS;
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
    use super::super::MailMergePreviewData;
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
