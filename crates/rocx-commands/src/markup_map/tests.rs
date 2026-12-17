use rocx_contracts::{MarkupFilter, MarkupViewMode, ResourceLimits};
use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
    REL_TYPE_OFFICE_DOCUMENT, WML_NS, project_final_paragraph_text,
    project_paragraph_for_markup_mode, write_zip_deterministic,
};

use super::ParagraphOffsetMap;

#[test]
fn offset_map_matches_store_projection_and_maps_ranges_cleanly() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t xml:space="preserve">A🦀 </w:t></w:r><w:del w:id="1" w:author="Bob"><w:r><w:delText xml:space="preserve">old </w:delText></w:r></w:del><w:ins w:id="2" w:author="Alice"><w:r><w:t xml:space="preserve">new</w:t></w:r></w:ins><w:r><w:t xml:space="preserve"> Z</w:t></w:r></w:p></w:body></w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let body = pkg.main_part().root.children[0].as_element().unwrap();
    let para = body.children[0].as_element().unwrap();
    let final_len = project_final_paragraph_text(para).encode_utf16().count();

    let mut hidden_bob = MarkupFilter::default();
    hidden_bob.hidden_authors.insert("Bob".to_owned());

    for mode in [
        MarkupViewMode::NoMarkup,
        MarkupViewMode::SimpleMarkup,
        MarkupViewMode::AllMarkup,
        MarkupViewMode::Original,
    ] {
        for filter in [&MarkupFilter::default(), &hidden_bob] {
            let expected = project_paragraph_for_markup_mode(para, mode, filter);
            let map = ParagraphOffsetMap::build(para, mode, filter);
            assert_eq!(map.total_proj(), expected.text.encode_utf16().count());
            assert_eq!(map.total_final(), final_len);
        }
    }

    // AllMarkup: "A🦀 "(4) + "old "(4, del) + "new"(3, ins) + " Z"(2)
    let all_map =
        ParagraphOffsetMap::build(para, MarkupViewMode::AllMarkup, &MarkupFilter::default());
    // Selection strictly inside <w:del> produces empty Final range.
    assert!(all_map.proj_to_final_ranges(4, 8).is_empty());
    // Selection across <w:del> maps to contiguous Final span across live text.
    assert_eq!(all_map.proj_to_final_ranges(3, 10), vec![(3, 6)]);

    // Original: "A🦀 "(4) + "old "(4, del) + <ins hidden> + " Z"(2 -> Final [7..9])
    let orig_map =
        ParagraphOffsetMap::build(para, MarkupViewMode::Original, &MarkupFilter::default());
    assert_eq!(orig_map.proj_to_final_ranges(8, 10), vec![(7, 9)]);
    assert_eq!(orig_map.proj_to_final_ranges(3, 10), vec![(3, 4), (7, 9)]);
    assert_eq!(orig_map.proj_to_final_after(8), 7);
}

#[test]
fn indexed_block_context_and_identity_length_match_full_scan_across_block_wrappers() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:r><w:t>Live</w:t></w:r><w:ins w:id="1" w:author="Alice"><w:r><w:t>+</w:t></w:r></w:ins></w:p>
                <w:del w:id="2" w:author="Bob"><w:p><w:r><w:delText>Gone</w:delText></w:r></w:p></w:del>
                <w:ins w:id="3" w:author="Alice"><w:p><w:r><w:t>Added</w:t></w:r></w:p></w:ins>
                <w:tbl><w:tr><w:trPr><w:del w:id="4" w:author="Bob"/></w:trPr><w:tc><w:p><w:r><w:delText>Row</w:delText></w:r></w:p></w:tc></w:tr><w:tr><w:trPr><w:ins w:id="5" w:author="Alice"/></w:trPr><w:tc><w:p><w:r><w:t>InsRow</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
              </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let part = pkg.main_part();
    let index = rocx_store::PartIndex::build(part);

    let mut hidden_bob = MarkupFilter::default();
    hidden_bob.hidden_authors.insert("Bob".to_owned());

    for &pid in index.paragraphs() {
        let elem = super::find_element_with_index(part, &index, pid).expect("indexed para");
        assert_eq!(elem.id, pid);
        assert_eq!(
            super::paragraph_final_utf16_len(elem),
            project_final_paragraph_text(elem).encode_utf16().count()
        );
        for mode in [
            MarkupViewMode::NoMarkup,
            MarkupViewMode::SimpleMarkup,
            MarkupViewMode::AllMarkup,
            MarkupViewMode::Original,
        ] {
            for filter in [&MarkupFilter::default(), &hidden_bob] {
                assert_eq!(
                    super::block_del_context_indexed(part, &index, pid, mode, filter),
                    super::block_del_context_in_part(part, pid, mode, filter)
                );
                assert_eq!(
                    super::project_paragraph_text_indexed(part, &index, elem, mode, filter),
                    super::project_paragraph_text_in_part(part, elem, mode, filter)
                );
                assert_eq!(
                    ParagraphOffsetMap::build_indexed(part, &index, elem, mode, filter),
                    ParagraphOffsetMap::build_in_part(part, elem, mode, filter)
                );
            }
        }
    }
}

fn collect_laid_out_blocks_para_ids(
    blocks: &[rocx_layout::BlockBox],
    out: &mut Vec<rocx_contracts::NodeId>,
) {
    for blk in blocks {
        match blk {
            rocx_layout::BlockBox::Paragraph(pb) => out.push(pb.paragraph_id),
            rocx_layout::BlockBox::Table(tbl) => {
                for row in tbl.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_laid_out_blocks_para_ids(&cell.blocks, out);
                    }
                }
            }
            rocx_layout::BlockBox::SubDocument(_) => {}
        }
    }
}

fn collect_laid_out_para_ids(layout: &rocx_layout::DocumentLayout) -> Vec<rocx_contracts::NodeId> {
    let mut out = Vec::new();
    for pg in layout.pages.iter() {
        for col in pg.columns.iter() {
            collect_laid_out_blocks_para_ids(&col.blocks, &mut out);
        }
    }
    out
}

#[test]
fn table_row_ins_and_del_visibility_matches_layout_and_search_across_markup_modes() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:tbl>
                  <w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                  <w:tr><w:tc><w:p><w:r><w:t>KeepRow</w:t></w:r></w:p></w:tc></w:tr>
                  <w:tr><w:trPr><w:ins w:id="10" w:author="Alice"/></w:trPr><w:tc><w:p><w:r><w:t>InsRow</w:t></w:r></w:p></w:tc></w:tr>
                  <w:tr><w:trPr><w:del w:id="11" w:author="Bob"/></w:trPr><w:tc><w:p><w:r><w:delText>DelRow</w:delText></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr>
              </w:body>
            </w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let mut session = crate::session::EditorSession::from_package(
        pkg,
        None,
        crate::session::SessionConfig::default(),
    )
    .expect("session");

    let mut hide_alice = MarkupFilter::default();
    hide_alice.hidden_authors.insert("Alice".to_owned());
    let mut hide_bob = MarkupFilter::default();
    hide_bob.hidden_authors.insert("Bob".to_owned());
    let hide_ins_del = MarkupFilter {
        show_insertions_deletions: false,
        ..MarkupFilter::default()
    };

    for mode in [
        MarkupViewMode::NoMarkup,
        MarkupViewMode::SimpleMarkup,
        MarkupViewMode::AllMarkup,
        MarkupViewMode::Original,
    ] {
        for filter in [
            &MarkupFilter::default(),
            &hide_alice,
            &hide_bob,
            &hide_ins_del,
        ] {
            session.set_markup_mode(mode);
            session.set_markup_filter(filter.clone());
            let layout = session.ensure_layout().expect("layout");
            let laid_out_pids = collect_laid_out_para_ids(layout);

            let part = session.package().main_part();
            let index = session.store().body().index();
            let mapped_visible_pids: Vec<_> = index
                .paragraphs()
                .iter()
                .copied()
                .filter(|&pid| {
                    super::block_del_context_indexed(part, index, pid, mode, filter).visible
                })
                .collect();
            assert_eq!(
                mapped_visible_pids, laid_out_pids,
                "visibility mismatch in {mode:?} / {filter:?}"
            );

            let ins_hits =
                crate::search::find_all(&session, "InsRow", &crate::search::FindOptions::default())
                    .expect("find InsRow");
            let del_hits =
                crate::search::find_all(&session, "DelRow", &crate::search::FindOptions::default())
                    .expect("find DelRow");

            assert_eq!(
                !ins_hits.is_empty(),
                mode != MarkupViewMode::Original,
                "InsRow search visibility mismatch in {mode:?} / {filter:?}"
            );
            let expect_del_visible = match mode {
                MarkupViewMode::Original => true,
                MarkupViewMode::AllMarkup => {
                    filter.show_insertions_deletions && filter.is_author_visible("Bob")
                }
                MarkupViewMode::NoMarkup | MarkupViewMode::SimpleMarkup => false,
            };
            assert_eq!(
                !del_hits.is_empty(),
                expect_del_visible,
                "DelRow search visibility mismatch in {mode:?} / {filter:?}"
            );
        }
    }
}

#[test]
fn offset_map_accounts_for_ruby_unit_atom_in_all_markup_and_original() {
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p>
                <w:r><w:t>A</w:t></w:r>
                <w:del w:id="1" w:author="Bob"><w:r><w:delText>old</w:delText></w:r></w:del>
                <w:r><w:ruby>
                    <w:rubyPr><w:rubyAlign w:val="center"/><w:hps w:val="10"/><w:hpsRaise w:val="18"/><w:hpsBaseText w:val="20"/><w:lid w:val="ja-JP"/></w:rubyPr>
                    <w:rt><w:r><w:t>かん</w:t></w:r></w:rt>
                    <w:rubyBase><w:r><w:t>漢</w:t></w:r></w:rubyBase>
                </w:ruby></w:r>
                <w:r><w:t>Tail</w:t></w:r>
            </w:p></w:body></w:document>"#
    );
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        ("word/document.xml".to_owned(), doc.as_bytes()),
    ])
    .unwrap();
    let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
    let body = pkg.main_part().root.children[0].as_element().unwrap();
    let para = body.children[0].as_element().unwrap();
    let final_text = project_final_paragraph_text(para);
    assert_eq!(final_text, "A\u{FFFC}Tail");
    let final_len = final_text.encode_utf16().count();

    for mode in [
        MarkupViewMode::NoMarkup,
        MarkupViewMode::AllMarkup,
        MarkupViewMode::Original,
    ] {
        let store_proj = project_paragraph_for_markup_mode(para, mode, &MarkupFilter::default());
        let map = ParagraphOffsetMap::build(para, mode, &MarkupFilter::default());
        assert_eq!(map.total_proj(), store_proj.text.encode_utf16().count());
        assert_eq!(map.total_final(), final_len);
        let tail_proj_start = store_proj.text.find("Tail").expect("Tail in projected");
        let tail_proj_utf16 = store_proj.text[..tail_proj_start].encode_utf16().count();
        assert_eq!(
            map.proj_to_final_after(tail_proj_utf16),
            2,
            "Tail start must map to final offset 2 after A + ruby in {mode:?}"
        );
        assert_eq!(
            map.final_to_proj(2),
            tail_proj_utf16,
            "final offset 2 must map back to Tail start in {mode:?}"
        );
        assert_eq!(
            map.proj_to_final_ranges(tail_proj_utf16, tail_proj_utf16 + 4),
            vec![(2, 6)],
            "Tail range must map to (2, 6) in {mode:?}"
        );
    }
}
