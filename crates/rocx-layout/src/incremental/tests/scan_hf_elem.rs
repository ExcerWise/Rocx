use super::*;

#[test]
fn scan_hf_elem_deps_marks_citation_as_dynamic_ref_and_hf_incremental_matches_full() {
    let mut alloc = rocx_store::NodeIdAllocator::new();
    let instr_el = rocx_store::OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::InstrText,
        prefix_tag: rocx_store::PrefixTag::W,
        namespace: rocx_store::XmlNamespace::Wml,
        local_name: Arc::from("instrText"),
        meta: None,
        attributes: Box::from([]),
        children: Box::from([rocx_store::OoxmlNode::Text(Arc::new(
            rocx_store::OoxmlText {
                id: alloc.alloc(),
                value: Box::from(" CITATION B20 \\l 1033 "),
            },
        ))]),
    };
    let fld_simple_el = rocx_store::OoxmlElement {
        id: alloc.alloc(),
        kind: rocx_store::NodeKind::FldSimple,
        prefix_tag: rocx_store::PrefixTag::W,
        namespace: rocx_store::XmlNamespace::Wml,
        local_name: Arc::from("fldSimple"),
        meta: None,
        attributes: Box::from([rocx_store::OoxmlAttribute::wml(
            "instr",
            " CITATION B20 \\l 1033 ",
        )]),
        children: Box::from([]),
    };
    let aliases = std::collections::BTreeMap::new();
    let mut sr1 = super::super::StyleRefTargetSet::default();
    let mut flags1 = (false, false, false);
    super::super::scan_hf_elem_deps(&instr_el, &mut flags1, &aliases, &mut sr1);
    assert!(
        flags1.2,
        "InstrText CITATION must set hf_depends_on_dynamic_refs"
    );
    let mut sr2 = super::super::StyleRefTargetSet::default();
    let mut flags2 = (false, false, false);
    super::super::scan_hf_elem_deps(&fld_simple_el, &mut flags2, &aliases, &mut sr2);
    assert!(
        flags2.2,
        "FldSimple CITATION must set hf_depends_on_dynamic_refs"
    );

    // Differential incremental test: Page 0 header has CITATION B20; body page 1 shifts B20 from [2] to [1].
    let header_xml = format!(
        r#"<w:hdr xmlns:w="{WML_NS}"><w:p>
                <w:r><w:t xml:space="preserve">HeaderRef </w:t></w:r>
                <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                <w:r><w:instrText xml:space="preserve"> CITATION B20 \l 1033 </w:instrText></w:r>
                <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                <w:r><w:t>(stale)</w:t></w:r>
                <w:r><w:fldChar w:fldCharType="end"/></w:r>
            </w:p></w:hdr>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
                <w:body>
                    <w:p><w:r><w:t>Page zero</w:t></w:r></w:p>
                    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t xml:space="preserve">Body </w:t></w:r></w:p>
                    <w:p><w:r><w:t xml:space="preserve">Tail </w:t></w:r></w:p>
                    <w:sectPr>
                        <w:headerReference w:type="default" r:id="rIdHdr"/>
                        <w:pgSz w:w="12240" w:h="15840"/>
                        <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                    </w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[crate::tests::ExtraTestPart {
            part_path: "word/header1.xml",
            content_type: rocx_store::CONTENT_TYPE_HEADER,
            rel_id: "rIdHdr",
            rel_type: rocx_store::REL_TYPE_HEADER,
            target: "header1.xml",
            xml: &header_xml,
        }],
    );
    let mut store = rocx_store::TreePackageStore::new(pkg);
    for (tag, last, year) in [("A19", "Alpha", "2019"), ("B20", "Beta", "2020")] {
        store
            .apply_lifecycle_op(
                &rocx_store::LifecycleOp::UpsertBibSource {
                    source: make_bib_source(tag, last, year),
                },
                rocx_store::TransactionOptions::interactive(),
            )
            .unwrap();
    }
    store
        .apply_lifecycle_op(
            &rocx_store::LifecycleOp::SetCitationStyle {
                style: rocx_contracts::CitationStyle::Ieee,
            },
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let paras = store.body().index().paragraphs().to_vec();
    for (pid, tag) in [(paras[2], "A19"), (paras[3], "B20")] {
        let end_off = rocx_store::project_final_paragraph_text(
            rocx_store::ops::find_element_in_part(store.package().main_part(), pid).unwrap(),
        )
        .encode_utf16()
        .count();
        store
            .transact_story(
                rocx_store::StoryScope::Body,
                [rocx_store::TreeDocOp::InsertCitation {
                    paragraph_id: pid,
                    offset: end_off,
                    tag: tag.to_owned(),
                    pages: None,
                    suppress_author: false,
                    suppress_year: false,
                    suppress_title: false,
                }],
                rocx_store::TransactionOptions::interactive(),
            )
            .unwrap();
    }

    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let inc0 =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .unwrap();
    let full0 = layout_document_full(&store.snapshot(), &measurer, None, &opts).unwrap();
    assert_eq!(inc0.layout_hash(), full0.layout_hash());

    // Insert B20 at start of body page 1 (before A19) while Page 0 is prefix-skipped.
    let chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertCitation {
                paragraph_id: paras[2],
                offset: 0,
                tag: "B20".to_owned(),
                pages: None,
                suppress_author: false,
                suppress_year: false,
                suppress_title: false,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let inc1 = layout_document_incremental(
        &store.snapshot(),
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&chg),
    )
    .unwrap();
    let full1 = layout_document_full(&store.snapshot(), &measurer, None, &opts).unwrap();
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);
    let hdr_field_glyphs: Vec<Vec<u32>> = inc1.pages[0]
        .headers
        .iter()
        .flat_map(|h| h.blocks.iter())
        .filter_map(|b| match b {
            crate::BlockBox::Paragraph(p) => Some(p),
            crate::BlockBox::Table(_) | crate::BlockBox::SubDocument(_) => None,
        })
        .flat_map(|p| p.lines.iter())
        .flat_map(|l| l.runs.iter())
        .filter(|r| r.kind == crate::PositionedRunKind::FieldResult)
        .map(|r| r.glyphs.iter().map(|g| g.glyph_id).collect())
        .collect();
    assert_eq!(hdr_field_glyphs.len(), 1);
    let expected_1 = rocx_fonts::TextMeasurer::shape_text(
        &measurer,
        "[1]",
        &rocx_fonts::script::FontFallbackSpec {
            ascii: Some("Calibri"),
            h_ansi: Some("Calibri"),
            east_asia: None,
            cs: None,
            hint: None,
        },
        false,
        unicode_script::Script::Latin,
        &rocx_fonts::ShapingOptions {
            font_size_pt: 12.0,
            ..rocx_fonts::ShapingOptions::default()
        },
    )
    .unwrap()
    .glyphs
    .iter()
    .map(|g| g.glyph_id)
    .collect::<Vec<_>>();
    assert_eq!(hdr_field_glyphs[0], expected_1);
}

#[test]
fn incremental_footnote_endnote_and_textbox_citations_match_full_layout() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"
                xmlns:wp="http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing"
                xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"
                xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                <w:body>
                    <w:p>
                        <w:r><w:drawing><wp:inline>
                            <wp:extent cx="1828800" cy="457200"/>
                            <wp:docPr id="1" name="TbxInc"/>
                            <a:graphic><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape">
                                <wps:wsp>
                                    <wps:cNvSpPr/>
                                    <wps:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="1828800" cy="457200"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></wps:spPr>
                                    <wps:txbx><w:txbxContent>
                                        <w:p>
                                            <w:r><w:t xml:space="preserve">Tbx </w:t></w:r>
                                            <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                                            <w:r><w:instrText xml:space="preserve"> CITATION Tbx1 \l 1033 </w:instrText></w:r>
                                            <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                                            <w:r><w:t>(stale)</w:t></w:r>
                                            <w:r><w:fldChar w:fldCharType="end"/></w:r>
                                        </w:p>
                                    </w:txbxContent></wps:txbx>
                                    <wps:bodyPr lIns="0" tIns="0" rIns="0" bIns="0"/>
                                </wps:wsp>
                            </a:graphicData></a:graphic>
                        </wp:inline></w:drawing></w:r>
                        <w:r><w:t>Ref</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r>
                    </w:p>
                    <w:p><w:r><w:br w:type="page"/></w:r></w:p>
                    <w:p><w:r><w:t xml:space="preserve">Tail body </w:t></w:r></w:p>
                    <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
                </w:body>
            </w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p>
                    <w:r><w:footnoteRef/><w:t xml:space="preserve"> Fn </w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> CITATION Foot3 \l 1033 </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>(stale)</w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p></w:footnote>
            </w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
                <w:endnote w:id="1"><w:p>
                    <w:r><w:endnoteRef/><w:t xml:space="preserve"> En </w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="begin"/></w:r>
                    <w:r><w:instrText xml:space="preserve"> CITATION End4 \l 1033 </w:instrText></w:r>
                    <w:r><w:fldChar w:fldCharType="separate"/></w:r>
                    <w:r><w:t>(stale)</w:t></w:r>
                    <w:r><w:fldChar w:fldCharType="end"/></w:r>
                </w:p></w:endnote>
            </w:endnotes>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[
            crate::tests::ExtraTestPart {
                part_path: "word/footnotes.xml",
                content_type: rocx_store::CONTENT_TYPE_FOOTNOTES,
                rel_id: "rIdFn",
                rel_type: rocx_store::REL_TYPE_FOOTNOTES,
                target: "footnotes.xml",
                xml: &footnotes_xml,
            },
            crate::tests::ExtraTestPart {
                part_path: "word/endnotes.xml",
                content_type: rocx_store::CONTENT_TYPE_ENDNOTES,
                rel_id: "rIdEn",
                rel_type: rocx_store::REL_TYPE_ENDNOTES,
                target: "endnotes.xml",
                xml: &endnotes_xml,
            },
        ],
    );
    let mut store = rocx_store::TreePackageStore::new(pkg);
    for (tag, last, year) in [
        ("Tbx1", "Tbx", "2021"),
        ("Body2", "Body", "2022"),
        ("Foot3", "Foot", "2023"),
        ("End4", "End", "2024"),
    ] {
        store
            .apply_lifecycle_op(
                &rocx_store::LifecycleOp::UpsertBibSource {
                    source: make_bib_source(tag, last, year),
                },
                rocx_store::TransactionOptions::interactive(),
            )
            .unwrap();
    }
    store
        .apply_lifecycle_op(
            &rocx_store::LifecycleOp::SetCitationStyle {
                style: rocx_contracts::CitationStyle::Ieee,
            },
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();

    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let inc0 =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .unwrap();
    let full0 = layout_document_full(&store.snapshot(), &measurer, None, &opts).unwrap();
    assert_eq!(inc0.layout_hash(), full0.layout_hash());
    assert_eq!(inc0.cited_tags.as_ref(), &["Tbx1", "Foot3", "End4"]);

    // Insert Body2 on Page 1 (Page 0 prefix-skipped, shifting Foot3 and End4 from [2],[3] to [3],[4]).
    let tail_id = *store.body().index().paragraphs().last().unwrap();
    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertCitation {
                paragraph_id: tail_id,
                offset: 0,
                tag: "Body2".to_owned(),
                pages: None,
                suppress_author: false,
                suppress_year: false,
                suppress_title: false,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let inc1 = layout_document_incremental(
        &store.snapshot(),
        &measurer,
        None,
        &opts,
        &mut cache,
        Some(&chg1),
    )
    .unwrap();
    let full1 = layout_document_full(&store.snapshot(), &measurer, None, &opts).unwrap();
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);
    assert_eq!(
        inc1.cited_tags.as_ref(),
        &["Tbx1", "Body2", "Foot3", "End4"]
    );
}

#[test]
fn m18_all_constructs_bundled_determinism_and_incremental_parity() {
    let pkg = rocx_store::new_document_from_template(
        &rocx_store::embedded_default_normal_dotx(),
        None,
        true,
    )
    .expect("blank template");
    let mut store = rocx_store::TreePackageStore::new(pkg);
    let p0 = store.body().index().paragraphs()[0];
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "M18 Corpus PageZero PageOne".to_owned(),
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("seed text");

    let (tbx1_id, eq_id) = seed_m18_images_shapes_and_diagrams(&mut store, p0);
    seed_m18_barcodes_media_and_controls(&mut store, p0);
    seed_m18_hf_and_notes_controls(&mut store, p0);

    let last_body_p = *store.body().index().paragraphs().last().unwrap();
    let split_offset = rocx_store::project_final_paragraph_text(
        rocx_store::ops::find_element_in_part(store.package().main_part(), last_body_p).unwrap(),
    )
    .encode_utf16()
    .count();
    store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertPageBreak {
                paragraph_id: last_body_p,
                offset: split_offset,
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("insert page break");
    let p_tail = *store.body().index().paragraphs().last().unwrap();
    let tail_sdt_chg = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [
                rocx_store::TreeDocOp::InsertText {
                    paragraph_id: p_tail,
                    offset: 0,
                    text: "TailBody ".to_owned(),
                },
                rocx_store::TreeDocOp::InsertContentControl {
                    anchor_id: p_tail,
                    range: Some((0, 0)),
                    kind: rocx_store::ContentControlKind::Date {
                        format: Some("yyyy-MM-dd".to_owned()),
                        locale: Some("en-US".to_owned()),
                    },
                    alias: Some("TailDate".to_owned()),
                    tag: Some("tail_date".to_owned()),
                    lock: None,
                    insert_after: true,
                    placeholder: None,
                    tab_index: Some(9),
                    required: false,
                    validation: None,
                },
            ],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("seed page 1 tail");
    let tail_sdt_id = find_created_sdt_id(store.package().main_part(), &tail_sdt_chg);

    let all_controls = rocx_store::list_document_content_controls(store.package());
    assert!(all_controls.len() >= 9);
    assert!(all_controls.iter().all(|c| c.validation_error.is_none()));

    let measurer_a = bundled_measurer();
    let measurer_b = bundled_measurer();
    let opts = LayoutOptions::default();

    // D9 bundled-only determinism across isolated FontRegistry instances.
    let full_a = layout_document_full(&store.snapshot(), &measurer_a, None, &opts).unwrap();
    let full_b = layout_document_full(&store.snapshot(), &measurer_b, None, &opts).unwrap();
    assert_eq!(full_a.layout_hash(), full_b.layout_hash());
    assert_eq!(full_a.pages, full_b.pages);
    assert!(full_a.pages.len() >= 2);

    // D12 initial + incremental Page 1 tail + SDT + linked textbox + equation edits.
    let mut cache = IncrementalLayoutCache::new();
    let inc0 = layout_document_incremental(
        &store.snapshot(),
        &measurer_a,
        None,
        &opts,
        &mut cache,
        None,
    )
    .unwrap();
    assert_eq!(inc0.layout_hash(), full_a.layout_hash());
    assert_eq!(inc0.pages, full_a.pages);

    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::InsertText {
                paragraph_id: p_tail,
                offset: 0,
                text: "Updated ".to_owned(),
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let inc1 = layout_document_incremental(
        &store.snapshot(),
        &measurer_a,
        None,
        &opts,
        &mut cache,
        Some(&chg1),
    )
    .unwrap();
    let full1 = layout_document_full(&store.snapshot(), &measurer_a, None, &opts).unwrap();
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);

    let chg2 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::SetContentControlValue {
                sdt_id: tail_sdt_id,
                value: rocx_store::ContentControlValue::Date {
                    full_date: Some("2026-11-27T00:00:00Z".to_owned()),
                    display_text: "2026-11-27".to_owned(),
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let inc2 = layout_document_incremental(
        &store.snapshot(),
        &measurer_a,
        None,
        &opts,
        &mut cache,
        Some(&chg2),
    )
    .unwrap();
    let full2 = layout_document_full(&store.snapshot(), &measurer_a, None, &opts).unwrap();
    assert_eq!(inc2.layout_hash(), full2.layout_hash());
    assert_eq!(inc2.pages, full2.pages);

    let chg3 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::UpdateShapeStyle {
                drawing_id: tbx1_id,
                update: rocx_store::ShapeUpdateSpec {
                    body_text: Some(
                        "Mutated linked text overflowing across chain boxes deterministically."
                            .to_owned(),
                    ),
                    ..rocx_store::ShapeUpdateSpec::default()
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let inc3 = layout_document_incremental(
        &store.snapshot(),
        &measurer_a,
        None,
        &opts,
        &mut cache,
        Some(&chg3),
    )
    .unwrap();
    let full3 = layout_document_full(&store.snapshot(), &measurer_a, None, &opts).unwrap();
    assert_eq!(inc3.layout_hash(), full3.layout_hash());
    assert_eq!(inc3.pages, full3.pages);

    let chg4 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::UpdateEquation {
                equation_id: eq_id,
                equation: rocx_store::EquationInput::Latex {
                    source: r"\int_0^1 \frac{x^2}{1+x^2}\,dx".to_owned(),
                    display: true,
                },
            }],
            rocx_store::TransactionOptions::interactive(),
        )
        .unwrap();
    let inc4 = layout_document_incremental(
        &store.snapshot(),
        &measurer_a,
        None,
        &opts,
        &mut cache,
        Some(&chg4),
    )
    .unwrap();
    let full4 = layout_document_full(&store.snapshot(), &measurer_a, None, &opts).unwrap();
    assert_eq!(inc4.layout_hash(), full4.layout_hash());
    assert_eq!(inc4.pages, full4.pages);
}

#[test]
fn incremental_layout_caps_caches_beyond_max_entries_without_rescanning() {
    let para_count = super::super::MAX_PREWALK_CACHE + 800;
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let mut doc = format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>"#);
    for i in 0..para_count {
        use std::fmt::Write as _;
        let _ = write!(doc, "<w:p><w:r><w:t>P{i}</w:t></w:r></w:p>");
    }
    doc.push_str("</w:body></w:document>");
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .expect("zip");
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .expect("pkg")
        .0;

    let measurer = bundled_measurer();
    let mut cache = IncrementalLayoutCache::new();
    let opts = LayoutOptions::default();
    let doc_layout = layout_document_incremental(&pkg, &measurer, None, &opts, &mut cache, None)
        .expect("layout large doc");

    assert!(!doc_layout.pages.is_empty());
    assert!(cache.prewalk_cache.len() <= super::super::MAX_PREWALK_CACHE);
    assert!(cache.built_items.len() <= super::super::MAX_BUILT_ITEM_CACHE);
}

#[test]
fn incremental_pg_num_start_parity_flip_invalidates_mirror_single_block_reuse() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
                <w:body>
                    <w:p>
                        <w:pPr>
                            <w:sectPr>
                                <w:pgSz w:w="12240" w:h="15840"/>
                                <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                            </w:sectPr>
                        </w:pPr>
                        <w:r><w:t>Section 1</w:t></w:r>
                    </w:p>
                    <w:p>
                        <w:pPr>
                            <w:mirrorIndents/>
                            <w:ind w:left="1440" w:right="360"/>
                            <w:pBdr><w:left w:val="single" w:sz="8" w:space="4" w:color="112233"/></w:pBdr>
                        </w:pPr>
                        <w:r><w:t>Section 2 mirrored paragraph</w:t></w:r>
                    </w:p>
                    <w:sectPr>
                        <w:pgSz w:w="12240" w:h="15840"/>
                        <w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/>
                    </w:sectPr>
                </w:body>
            </w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:swapBordersFacingPages/></w:compat></w:settings>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let mut store = rocx_store::TreePackageStore::new(pkg);
    let measurer = bundled_measurer();
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();

    // Cold layout: Section 1 is display page 1 (odd), Section 2 is display page 2 (even -> x0 = 90pt, border swapped to right).
    let inc0 =
        layout_document_incremental(&store.snapshot(), &measurer, None, &opts, &mut cache, None)
            .expect("cold");
    let full0 = layout_document_full(&store.snapshot(), &measurer, None, &opts).expect("full0");
    assert_eq!(inc0.layout_hash(), full0.layout_hash());
    assert_eq!(inc0.pages[1].display_page_number, 2);
    let crate::BlockBox::Paragraph(p0) = &inc0.pages[1].columns[0].blocks[0] else {
        panic!("expected sec2 paragraph on page 2");
    };
    assert!((p0.lines[0].rect.x0 - 90.0).abs() < 0.5);

    // Flip Section 1 pgNumStart -> 2: Section 2 stays on physical page_idx 1 with unchanged sec_spec_digest,
    // but display_page_number flips from 2 (even) to 3 (odd -> x0 = 144pt, border on left).
    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::SetSectionPageNumberStart { start: Some(2) }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("set pgNumStart=2");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("inc1");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_eq!(inc1.pages[1].display_page_number, 3);
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);
    let crate::BlockBox::Paragraph(p1) = &inc1.pages[1].columns[0].blocks[0] else {
        panic!("expected sec2 paragraph on page 3");
    };
    assert!((p1.lines[0].rect.x0 - 144.0).abs() < 0.5);

    // Flip back to pgNumStart -> 1: parity flips back to even (x0 = 90pt).
    let chg2 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::SetSectionPageNumberStart { start: Some(1) }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("set pgNumStart=1");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("inc2");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_eq!(inc2.pages[1].display_page_number, 2);
    assert_eq!(inc2.layout_hash(), full2.layout_hash());
    assert_eq!(inc2.pages, full2.pages);
    let crate::BlockBox::Paragraph(p2) = &inc2.pages[1].columns[0].blocks[0] else {
        panic!("expected sec2 paragraph on page 2");
    };
    assert!((p2.lines[0].rect.x0 - 90.0).abs() < 0.5);
}

#[test]
fn incremental_multicolumn_footnote_removal_clears_col_reserves_and_matches_full() {
    let mut body_paras = String::new();
    body_paras.push_str(
        r#"<w:p><w:r><w:t>Cited lead line.</w:t><w:footnoteReference w:id="1"/></w:r></w:p>"#,
    );
    for i in 0..8 {
        body_paras.push_str(&format!(
            "<w:p><w:r><w:t>Column body line {i} filling available column height.</w:t></w:r></w:p>"
        ));
    }
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_paras}<w:sectPr><w:pgSz w:w="12240" w:h="4400"/><w:pgMar w:top="720" w:right="1440" w:bottom="720" w:left="1440"/><w:cols w:num="2" w:space="720"/></w:sectPr></w:body></w:document>"#
    );
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t xml:space="preserve"> Multi-line footnote body occupying column zero bottom reserve cleanly across lines.</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri" w:hAnsi="Calibri"/><w:sz w:val="24"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="http://schemas.microsoft.com/office/word" w:val="15"/></w:compat></w:settings>"#
    );
    let pkg = crate::tests::build_test_pkg_extra(
        &doc,
        &styles,
        &settings,
        None,
        None,
        &[crate::tests::ExtraTestPart {
            part_path: "word/footnotes.xml",
            content_type: rocx_store::CONTENT_TYPE_FOOTNOTES,
            rel_id: "rIdFn",
            rel_type: rocx_store::REL_TYPE_FOOTNOTES,
            target: "footnotes.xml",
            xml: &footnotes_xml,
        }],
    );
    let mut store = rocx_store::TreePackageStore::new(pkg);
    let measurer = rocx_fonts::ShapedTextMeasurer::new(std::sync::Arc::new(
        rocx_fonts::FontRegistry::new(rocx_fonts::DiscoveryMode::BundledOnly),
    ));
    let opts = LayoutOptions::default();
    let mut cache = IncrementalLayoutCache::new();
    let paras = store.body().index().paragraphs().to_vec();

    let snap0 = store.snapshot();
    let inc0 = layout_document_incremental(&snap0, &measurer, None, &opts, &mut cache, None)
        .expect("cold multicol fn");
    let full0 = layout_document_full(&snap0, &measurer, None, &opts).expect("full0");
    assert_eq!(inc0.layout_hash(), full0.layout_hash());
    assert_eq!(inc0.pages, full0.pages);
    assert!(!inc0.pages[0].footnotes.is_empty());
    let col0_blocks_with_fn = inc0.pages[0].columns[0].blocks.len();
    let fn_neg0 = &cache
        .prev_state
        .as_ref()
        .expect("cached state")
        .fn_negotiation;
    assert!(
        fn_neg0.col_reserves_pt.contains_key(&(0, 0)),
        "expected column (0, 0) footnote reserve before deletion"
    );

    // Remove the footnote-bearing paragraph on warm-inherited page 0.
    let chg1 = store
        .transact_story(
            rocx_store::StoryScope::Body,
            [rocx_store::TreeDocOp::DeleteBlock { block_id: paras[0] }],
            rocx_store::TransactionOptions::interactive(),
        )
        .expect("delete cited paragraph");
    let snap1 = store.snapshot();
    let inc1 = layout_document_incremental(&snap1, &measurer, None, &opts, &mut cache, Some(&chg1))
        .expect("warm delete footnote");
    let full1 = layout_document_full(&snap1, &measurer, None, &opts).expect("full1");
    assert_eq!(inc1.layout_hash(), full1.layout_hash());
    assert_eq!(inc1.pages, full1.pages);
    assert!(inc1.pages[0].footnotes.is_empty());
    assert!(
        inc1.pages[0].columns[0].blocks.len() >= col0_blocks_with_fn,
        "removing footnote must restore full column height: with_fn={}, without_fn={}",
        col0_blocks_with_fn,
        inc1.pages[0].columns[0].blocks.len()
    );
    let fn_neg1 = &cache
        .prev_state
        .as_ref()
        .expect("cached state")
        .fn_negotiation;
    assert!(
        fn_neg1.col_reserves_pt.is_empty() && fn_neg1.col_max_body_y_pt.is_empty(),
        "stale col_reserves_pt / col_max_body_y_pt must be cleared: reserves={:?}, caps={:?}",
        fn_neg1.col_reserves_pt,
        fn_neg1.col_max_body_y_pt
    );

    // Undo restores the multi-column footnote and matches full layout bit-for-bit.
    let chg2 = store.undo().expect("undo delete");
    let snap2 = store.snapshot();
    let inc2 = layout_document_incremental(&snap2, &measurer, None, &opts, &mut cache, Some(&chg2))
        .expect("warm undo");
    let full2 = layout_document_full(&snap2, &measurer, None, &opts).expect("full2");
    assert_eq!(inc2.layout_hash(), full2.layout_hash());
    assert_eq!(inc2.pages, full2.pages);
    assert!(!inc2.pages[0].footnotes.is_empty());
    assert!(
        cache
            .prev_state
            .as_ref()
            .expect("cached state")
            .fn_negotiation
            .col_reserves_pt
            .contains_key(&(0, 0))
    );
}
