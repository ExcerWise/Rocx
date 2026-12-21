use super::*;

#[test]
fn word_authored_paragraph_subdoc_layouts_unlocked_by_default_and_propagates_locked_hook() {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_RELS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_STYLES, REL_TYPE_SUBDOCUMENT,
        RELS_NS, write_zip_deterministic,
    };

    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId5" Type="{REL_TYPE_SUBDOCUMENT}" Target="chapters/ch1.docx" TargetMode="External"/></Relationships>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body><w:p><w:subDoc r:id="rId5"/></w:p><w:sectPr/></w:body></w:document>"#
    );
    let styles = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
    ])
    .expect("zip");
    let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
    let measurer = bundled_measurer();
    let mut cache = crate::IncrementalLayoutCache::new();

    let default_opts = LayoutOptions::default();
    let full_unlocked = layout_document_full(&pkg, &measurer, None, &default_opts).unwrap();
    let inc_unlocked =
        crate::layout_document_incremental(&pkg, &measurer, None, &default_opts, &mut cache, None)
            .unwrap();
    assert_eq!(
        full_unlocked.pages[0].content_hash(),
        inc_unlocked.pages[0].content_hash()
    );
    let sub_unlocked = full_unlocked.pages[0].columns[0]
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockBox::SubDocument(s) => Some(s),
            _ => None,
        })
        .expect("SubDocumentBox");
    assert_eq!(sub_unlocked.rel_id, "rId5");
    assert_eq!(sub_unlocked.target_path, "chapters/ch1.docx");
    assert!(!sub_unlocked.locked);

    let locked_opts = LayoutOptions {
        locked_subdoc_rel_ids: std::collections::BTreeSet::from(["rId5".to_owned()]),
        ..LayoutOptions::default()
    };
    let full_locked = layout_document_full(&pkg, &measurer, None, &locked_opts).unwrap();
    let inc_locked =
        crate::layout_document_incremental(&pkg, &measurer, None, &locked_opts, &mut cache, None)
            .unwrap();
    assert_eq!(
        full_locked.pages[0].content_hash(),
        inc_locked.pages[0].content_hash()
    );
    assert_ne!(
        full_unlocked.pages[0].content_hash(),
        full_locked.pages[0].content_hash()
    );
    let sub_locked = inc_locked.pages[0].columns[0]
        .blocks
        .iter()
        .find_map(|b| match b {
            BlockBox::SubDocument(s) => Some(s),
            _ => None,
        })
        .expect("locked SubDocumentBox");
    assert!(sub_locked.locked);
}

#[test]
fn korean_hangul_eojeol_word_wrap_breaks_at_spaces_not_mid_word() {
    let text = "대한민국 헌법은 자유민주적 기본질서를 존중합니다.";
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:wordWrap w:val="1"/></w:pPr>
                    <w:r><w:t>{text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="3000" w:h="4000"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();

    for mode in [
        rocx_contracts::ParagraphComposerMode::Greedy,
        rocx_contracts::ParagraphComposerMode::MultiLine,
    ] {
        let opts = LayoutOptions {
            paragraph_composer: Some(mode),
            ..LayoutOptions::default()
        };
        let layout = layout_document_full(&pkg, &measurer, None, &opts).expect("layout");
        let BlockBox::Paragraph(para) = &layout.pages[0].columns[0].blocks[0] else {
            panic!("expected paragraph");
        };
        assert!(
            para.lines.len() >= 2,
            "expected multiple wrapped lines in {mode:?}"
        );
        let chars: Vec<char> = text.chars().collect();
        for line in para.lines.iter().take(para.lines.len() - 1) {
            let end = line.utf16_end as usize;
            assert!(end > 0 && end < chars.len(), "unexpected line end {end}");
            let left = chars[end - 1];
            let right = chars[end];
            assert!(
                left == ' ' || right == ' ',
                "Hangul word split mid-word in {mode:?} at {end} between '{left}' and '{right}' in lines: {:?}",
                para.lines
                    .iter()
                    .map(|l| chars[l.utf16_start as usize..l.utf16_end as usize]
                        .iter()
                        .collect::<String>())
                    .collect::<Vec<_>>()
            );
        }
    }

    // With wordWrap explicitly disabled, syllable-level breaking is permitted.
    let char_wrap_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:wordWrap w:val="0"/></w:pPr>
                    <w:r><w:t>{text}</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="3000" w:h="4000"/><w:pgMar w:top="360" w:right="360" w:bottom="360" w:left="360"/></w:sectPr>
            </w:body></w:document>"#
    );
    let char_wrap_pkg =
        crate::tests::build_test_pkg(&char_wrap_doc, &styles, &settings, None, None);
    let char_layout =
        layout_document_full(&char_wrap_pkg, &measurer, None, &LayoutOptions::default())
            .expect("char wrap layout");
    let BlockBox::Paragraph(char_para) = &char_layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph");
    };
    assert!(char_para.lines.len() >= 2);
    let first_end = char_para.lines[0].utf16_end as usize;
    let chars: Vec<char> = text.chars().collect();
    assert!(
        chars[first_end - 1] != ' ' && chars[first_end] != ' ',
        "expected syllable-level break when wordWrap=0"
    );
}

#[test]
fn overflowing_tabs_with_following_text_wrap_while_trailing_tabs_stay() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="708"/></w:settings>"#);

    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:r><w:t>Left text filling almost the full line width before tabs ___________________________</w:t><w:tab/><w:tab/><w:tab/><w:tab/><w:tab/><w:tab/><w:tab/><w:tab/><w:t>RightLabel</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:t>Trailing text filling almost the full line width ___________________________</w:t><w:tab/><w:tab/><w:t>   </w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="11906" w:h="16838"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("tab wrap layout");

    let BlockBox::Paragraph(p_wrap) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph 0");
    };
    assert_eq!(
        p_wrap.lines.len(),
        2,
        "overflowing tabs must wrap to line 2"
    );
    let last_run = p_wrap.lines[1].runs.last().expect("RightLabel run");
    // Tab 1 lands on the final stop on line 1; the remaining 7 tabs (7 * 35.4pt = 247.8pt from left margin 72pt => 319.8pt) wrap onto line 2.
    assert!(
        (last_run.x_pt - 319.8).abs() < 1.0,
        "wrapped tabs should position RightLabel at ~319.8pt on line 2, got x_pt={}",
        last_run.x_pt
    );

    let BlockBox::Paragraph(p_trail) = &layout.pages[0].columns[0].blocks[1] else {
        panic!("expected paragraph 1");
    };
    assert_eq!(
        p_trail.lines.len(),
        1,
        "trailing whitespace/tabs at end of line must not create a blank line"
    );
}

#[test]
fn center_and_right_alignment_shift_lines_with_left_or_default_tabs_not_anchored_tabs() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#);
    // Content width = 10000 - 2*1000 = 8000 twips = 400pt (x=50..450 relative to page, 0..400 relative to col).
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="2000" w:leader="dot"/></w:tabs><w:jc w:val="center"/></w:pPr>
                    <w:r><w:t>Start</w:t><w:tab/><w:t>End</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:jc w:val="right"/></w:pPr>
                    <w:r><w:t>A</w:t><w:tab/><w:t>B</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="right" w:pos="6000"/></w:tabs><w:jc w:val="center"/></w:pPr>
                    <w:r><w:t>Left</w:t><w:tab/><w:t>RightAnchored</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="10000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("tabbed alignment layout");

    let blocks = &layout.pages[0].columns[0].blocks;
    // 1) Centered paragraph with left dot-leader tab: symmetric in col [50..450] and leader moves with run.
    let BlockBox::Paragraph(p_ctr) = &blocks[0] else {
        panic!("expected p0");
    };
    let line0 = &p_ctr.lines[0];
    let x0 = line0.runs.first().unwrap().x_pt;
    let x1 = line0.runs.last().map(|r| r.x_pt + r.width_pt).unwrap();
    let left_gap = x0 - 50.0;
    let right_gap = 450.0 - x1;
    assert!(
        (left_gap - right_gap).abs() < 1.0 && left_gap > 100.0,
        "centered tabbed line must center symetrically in [50..450]: x0={x0}, x1={x1}"
    );
    assert_eq!(line0.tab_leaders.len(), 1);
    let tl = &line0.tab_leaders[0];
    assert!(
        tl.rect.x0 > x0 && tl.rect.x1 <= line0.runs.last().unwrap().x_pt + 0.5,
        "tab leader must shift along with centered runs"
    );

    // 2) Right-aligned paragraph with default tab: last run aligns flush to right margin x=450.
    let BlockBox::Paragraph(p_rgt) = &blocks[1] else {
        panic!("expected p1");
    };
    let r_end = p_rgt.lines[0]
        .runs
        .last()
        .map(|r| r.x_pt + r.width_pt)
        .unwrap();
    assert!(
        (r_end - 450.0).abs() < 1.0,
        "right-aligned tabbed line must end at right margin 450.0, got {r_end}"
    );

    // 3) Centered paragraph with anchored right tab at 6000 twips (300pt from col left = x=350): must stay at 350.
    let BlockBox::Paragraph(p_anc) = &blocks[2] else {
        panic!("expected p2");
    };
    let first_x0 = p_anc.lines[0].runs.first().unwrap().x_pt;
    let anchored_x1 = p_anc.lines[0]
        .runs
        .last()
        .map(|r| r.x_pt + r.width_pt)
        .unwrap();
    assert!(
        (first_x0 - 50.0).abs() < 0.5 && (anchored_x1 - 350.0).abs() < 1.0,
        "anchored right tab must not be double-shifted: first_x0={first_x0}, anchored_x1={anchored_x1}"
    );
}

#[test]
fn center_and_right_alignment_ignore_trailing_spaces() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Hello</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t xml:space="preserve">Hello                    </w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t>End</w:t></w:r></w:p>
                <w:p><w:pPr><w:jc w:val="right"/></w:pPr><w:r><w:t xml:space="preserve">End          </w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="10000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("trailing spaces layout");

    let blocks = &layout.pages[0].columns[0].blocks;
    let x0_of = |idx: usize| -> f64 {
        let BlockBox::Paragraph(p) = &blocks[idx] else {
            panic!("expected para {idx}");
        };
        p.lines[0].runs[0].x_pt
    };
    assert!(
        (x0_of(0) - x0_of(1)).abs() < 0.5,
        "centered line with trailing spaces shifted: {} vs {}",
        x0_of(0),
        x0_of(1)
    );
    assert!(
        (x0_of(2) - x0_of(3)).abs() < 0.5,
        "right line with trailing spaces shifted: {} vs {}",
        x0_of(2),
        x0_of(3)
    );
}

#[test]
fn hanging_indent_provides_automatic_left_tab_stop_unless_no_tab_hang_ind_is_set() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="18"/></w:rPr></w:style></w:styles>"#
    );
    // Page width 7588 twips = 379.4pt, margins 1000 twips = 50pt => col [50..329.4] (width 279.4pt).
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="right" w:pos="9214"/></w:tabs><w:ind w:left="370" w:hanging="301"/></w:pPr>
                    <w:r><w:tab/><w:t>Anzahl</w:t><w:tab/><w:t>12</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="500"/><w:tab w:val="right" w:pos="9214"/></w:tabs><w:ind w:left="720" w:hanging="360"/></w:pPr>
                    <w:r><w:tab/><w:t>CustomFirst</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="7588" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let default_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let no_hang_settings = format!(
        r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:noTabHangInd/></w:compat></w:settings>"#
    );
    let measurer = bundled_measurer();

    let pkg_def = crate::tests::build_test_pkg(&doc, &styles, &default_settings, None, None);
    let lay_def = layout_document_full(&pkg_def, &measurer, None, &LayoutOptions::default())
        .expect("hanging auto tab layout");
    let BlockBox::Paragraph(p0) = &lay_def.pages[0].columns[0].blocks[0] else {
        panic!("expected p0");
    };
    assert_eq!(p0.lines.len(), 1);
    let first_x0 = p0.lines[0].runs[0].x_pt;
    let second_x1 = p0.lines[0].runs[1].x_pt + p0.lines[0].runs[1].width_pt;
    // First tab lands at margin (50pt) + left indent (370 twips = 18.5pt) = 68.5pt.
    assert!(
        (first_x0 - 68.5).abs() < 0.5,
        "first tab must land at hanging left indent 68.5pt, got {first_x0}"
    );
    // Second tab reaches clamped right tab at col right edge (50 + 279.4 = 329.4pt).
    assert!(
        (second_x1 - 329.4).abs() < 1.0,
        "second tab must land flush at right edge 329.4pt, got {second_x1}"
    );

    let BlockBox::Paragraph(p1) = &lay_def.pages[0].columns[0].blocks[1] else {
        panic!("expected p1");
    };
    // Custom tab at 500 twips (25pt, after line-0 start 18pt) precedes hanging indent (36pt), so it wins: 50 + 25 = 75pt.
    assert!(
        (p1.lines[0].runs[0].x_pt - 75.0).abs() < 0.5,
        "earlier custom tab at 75pt must override hanging indent, got {}",
        p1.lines[0].runs[0].x_pt
    );

    let pkg_no = crate::tests::build_test_pkg(&doc, &styles, &no_hang_settings, None, None);
    let lay_no = layout_document_full(&pkg_no, &measurer, None, &LayoutOptions::default())
        .expect("noTabHangInd layout");
    let BlockBox::Paragraph(p0_no) = &lay_no.pages[0].columns[0].blocks[0] else {
        panic!("expected p0 with noTabHangInd");
    };
    // With noTabHangInd, the first tab jumps directly to the right tab stop, overflowing "12" to line 2 or pushing right.
    assert!(
        p0_no.lines[0].runs[0].x_pt > 250.0,
        "noTabHangInd must skip hanging indent stop and jump to right tab stop, got {}",
        p0_no.lines[0].runs[0].x_pt
    );
}

#[test]
fn tab_wraps_with_overflowing_first_unbreakable_word_onto_next_line() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="709"/></w:settings>"#);
    // Content width = 10000 - 2000 = 8000 twips = 400pt (x=50..450). Custom left tab at 4111 twips = 205.55pt.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="4111"/></w:tabs><w:ind w:left="360" w:hanging="360"/></w:pPr>
                    <w:r><w:t>Abschlussdokumente, Pruefungsbescheide, alpha </w:t><w:tab/><w:t>Studienabschlussbescheinigungen</w:t></w:r>
                </w:p>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="4111"/></w:tabs></w:pPr>
                    <w:r><w:t>Short </w:t><w:tab/><w:t>Fits</w:t></w:r>
                </w:p>
                <w:p>
                    <w:r><w:tab/><w:t>SupercalifragilisticexpialidociousSupercalifragilisticexpialidociousSupercalifragilisticexpialidocious</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="10000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("tab word wrap layout");

    let blocks = &layout.pages[0].columns[0].blocks;
    // 1) Tab + overflowing unbreakable word wraps together to line 2 and aligns at custom tab stop (50 + 205.55 = 255.55pt).
    let BlockBox::Paragraph(p0) = &blocks[0] else {
        panic!("expected p0");
    };
    assert_eq!(
        p0.lines.len(),
        2,
        "tab + overflowing word must wrap to line 2"
    );
    assert_eq!(p0.lines[1].runs.len(), 1);
    assert!(
        (p0.lines[1].runs[0].x_pt - 255.55).abs() < 1.0,
        "wrapped tab must align word at 255.55pt, got {}",
        p0.lines[1].runs[0].x_pt
    );

    // 2) Tab + fitting word remains on line 1.
    let BlockBox::Paragraph(p1) = &blocks[1] else {
        panic!("expected p1");
    };
    assert_eq!(p1.lines.len(), 1);
    assert!((p1.lines[0].runs[1].x_pt - 255.55).abs() < 1.0);

    // 3) Leading tab + overlong unbreakable word terminates cleanly via emergency break.
    let BlockBox::Paragraph(p2) = &blocks[2] else {
        panic!("expected p2");
    };
    assert!(p2.lines.len() >= 2);
}

#[test]
fn next_column_break_starts_new_page_when_column_or_page_geometry_changes() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Two-col first paragraph</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="continuous"/><w:pgSz w:w="12000" w:h="16000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/><w:cols w:num="2" w:space="400"/></w:sectPr></w:pPr></w:p>
                <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Centered OneCol Heading</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="nextColumn"/><w:pgSz w:w="12000" w:h="16000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Landscape SameColCount</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="nextColumn"/><w:pgSz w:w="16000" w:h="12000" w:orient="landscape"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("nextColumn geometry change layout");

    // Page 0: 2-col section; Page 1: 1-col nextColumn section (starts new page instead of column 2);
    // Page 2: landscape nextColumn section with different page size.
    assert_eq!(layout.pages.len(), 3);
    assert_eq!(layout.pages[1].columns.len(), 1);
    let BlockBox::Paragraph(heading) = &layout.pages[1].columns[0].blocks[0] else {
        panic!("expected centered heading on page 1");
    };
    let run = &heading.lines[0].runs[0];
    let center_x = run.x_pt + run.width_pt * 0.5;
    // Full 1-col width is 12000 twips = 600pt => center is 300.0pt.
    assert!(
        (center_x - 300.0).abs() < 1.5,
        "1-col nextColumn heading must center on full page (300pt), got {center_x}"
    );
    assert!(layout.pages[2].width_pt > layout.pages[2].height_pt);

    // Matching 2-col -> 2-col nextColumn advances into column 2 on the same page.
    let same_geom_doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Left Col Text</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="nextColumn"/><w:pgSz w:w="12000" w:h="16000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/><w:cols w:num="2" w:space="400"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Right Col Text</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="nextColumn"/><w:pgSz w:w="12000" w:h="16000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/><w:cols w:num="2" w:space="400"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg2 = crate::tests::build_test_pkg(&same_geom_doc, &styles, &settings, None, None);
    let lay2 = layout_document_full(&pkg2, &measurer, None, &LayoutOptions::default())
        .expect("matching nextColumn layout");
    assert_eq!(lay2.pages.len(), 1);
    assert_eq!(lay2.pages[0].columns.len(), 2);
    assert!(!lay2.pages[0].columns[0].blocks.is_empty());
    assert!(!lay2.pages[0].columns[1].blocks.is_empty());
}

#[test]
fn tab_followed_by_leading_space_stays_on_line_while_word_wraps() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Arial" w:hAnsi="Arial"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
    );
    let settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="720"/></w:settings>"#);
    // Content width = 6000 - 2000 = 4000 twips = 200pt (x=50..250). Custom tab at 3800 twips = 190pt fits on line 1.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:tabs><w:tab w:val="left" w:pos="3800"/></w:tabs></w:pPr>
                    <w:r><w:t>Prefix text </w:t><w:tab/><w:t xml:space="preserve"> LongFollowingWord</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="6000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("tab leading space");
    let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph");
    };
    assert_eq!(p.lines.len(), 2, "expected 2 lines, got {}", p.lines.len());
    assert!(
        (p.lines[1].runs[0].x_pt - 50.0).abs() < 1.0,
        "wrapped word after tab+space must start at left margin 50pt (not tab stop), got {}",
        p.lines[1].runs[0].x_pt
    );
}

#[test]
fn attr_twips_f64_parses_decimal_and_signed_twips() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl>
                    <w:tblPr>
                        <w:tblpPr w:horzAnchor="page" w:vertAnchor="page" w:tblpX="108.0" w:tblpY="0.0"/>
                        <w:tblW w:w="4320.0" w:type="dxa"/>
                    </w:tblPr>
                    <w:tblGrid><w:gridCol w:w="2160.0"/><w:gridCol w:w="2160.0"/></w:tblGrid>
                    <w:tr>
                        <w:trPr><w:trHeight w:val="720.0" w:hRule="exact"/></w:trPr>
                        <w:tc><w:p><w:r><w:t>A</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>B</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:sectPr><w:pgSz w:w="10000" w:h="14000"/><w:pgMar w:top="1000" w:right="1000" w:bottom="1000" w:left="1000"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let body = &pkg.main_part().root;
    let tbl = find_wml_child(find_wml_child(body, "body").expect("body"), "tbl").expect("tbl");
    let tbl_pr = find_wml_child(tbl, "tblPr").expect("tblPr");
    let tblp_pr = find_wml_child(tbl_pr, "tblpPr").expect("tblpPr");
    assert!((super::super::attr_twips_f64(tblp_pr, "tblpX").expect("108.0") - 5.4).abs() < 1e-6);
    assert_eq!(super::super::attr_twips_f64(tblp_pr, "tblpY"), Some(0.0));
    let grid = find_wml_child(tbl, "tblGrid").expect("tblGrid");
    let col = find_wml_child(grid, "gridCol").expect("gridCol");
    assert!((super::super::attr_twips_f64(col, "w").expect("2160.0") - 108.0).abs() < 1e-6);

    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("decimal twips layout");
    let BlockBox::Table(t) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected table");
    };
    assert!((t.rect.x0 - 5.4).abs() < 0.5);
    assert!((t.rect.height() - 36.0).abs() < 0.5);
}

#[test]
fn odd_page_break_checks_physical_page_parity_across_pg_num_restart() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"><w:mirrorMargins/></w:settings>"#);
    let doc1 = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/><w:pgNumType w:fmt="upperRoman"/></w:sectPr></w:pPr><w:r><w:t>Sec 1 odd</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/><w:pgNumType w:start="1"/></w:sectPr></w:pPr><w:r><w:t>Sec 2 restart 1</w:t></w:r></w:p>
                <w:p><w:r><w:t>Sec 3 odd no restart</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg1 = crate::tests::build_test_pkg(&doc1, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let lay1 = layout_document_full(&pkg1, &measurer, None, &LayoutOptions::default())
        .expect("oddPage restart layout");
    assert_eq!(lay1.pages.len(), 5, "expected 5 pages with fillers");
    assert!(!lay1.pages[0].is_blank_filler);
    assert!(lay1.pages[1].is_blank_filler);
    assert!(!lay1.pages[2].is_blank_filler);
    assert_eq!(lay1.pages[2].display_page_number, 1);
    assert!((lay1.pages[2].columns[0].rect.x0 - 108.0).abs() < 0.5);
    assert!(lay1.pages[3].is_blank_filler);
    assert!(!lay1.pages[4].is_blank_filler);
    assert_eq!(lay1.pages[4].display_page_number, 3);

    // Two-page Sec 1 ends on physical page 2 (even), so oddPage + w:start="1" must NOT insert a blank filler.
    let doc2 = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Sec 1 p1</w:t><w:br w:type="page"/><w:t>Sec 1 p2</w:t></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/></w:sectPr></w:pPr></w:p>
                <w:p><w:r><w:t>Sec 2 restart 1 on p3</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="oddPage"/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1077" w:bottom="1440" w:left="2160"/><w:pgNumType w:start="1"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg2 = crate::tests::build_test_pkg(&doc2, &styles, &settings, None, None);
    let lay2 = layout_document_full(&pkg2, &measurer, None, &LayoutOptions::default())
        .expect("even-ending oddPage layout");
    assert_eq!(lay2.pages.len(), 3, "no filler after 2-page Sec 1");
    assert!(!lay2.pages[2].is_blank_filler);
    assert_eq!(lay2.pages[2].display_page_number, 1);
}

#[test]
fn empty_num_fmt_none_marker_does_not_emit_phantom_suffix_tab() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
                <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman"/><w:sz w:val="24"/></w:rPr></w:style>
                <w:style w:type="paragraph" w:styleId="ListPara"><w:basedOn w:val="Normal"/><w:pPr><w:ind w:left="720"/></w:pPr></w:style>
            </w:styles>"#
    );
    let settings =
        format!(r#"<w:settings xmlns:w="{WML_NS}"><w:defaultTabStop w:val="708"/></w:settings>"#);
    let numbering = format!(
        r#"<w:numbering xmlns:w="{WML_NS}">
                <w:abstractNum w:abstractNumId="1">
                    <w:lvl w:ilvl="0">
                        <w:start w:val="1"/>
                        <w:numFmt w:val="none"/>
                        <w:lvlText w:val="%1"/>
                        <w:pPr><w:tabs><w:tab w:val="num" w:pos="0"/></w:tabs><w:ind w:left="0" w:firstLine="0"/></w:pPr>
                    </w:lvl>
                </w:abstractNum>
                <w:num w:numId="1"><w:abstractNumId w:val="1"/></w:num>
            </w:numbering>"#
    );
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p>
                    <w:pPr><w:pStyle w:val="ListPara"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="1"/></w:numPr></w:pPr>
                    <w:r><w:tab/><w:tab/><w:t>Hello</w:t></w:r>
                </w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, Some(&numbering));
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("empty marker tab layout");
    let BlockBox::Paragraph(p) = &layout.pages[0].columns[0].blocks[0] else {
        panic!("expected paragraph");
    };
    let hello_run = p.lines[0]
        .runs
        .iter()
        .find(|r| r.kind == crate::PositionedRunKind::Text)
        .expect("Hello text run");
    // Margin 72.0pt + level indent left=0 + two default tab stops (2 * 35.4pt = 70.8pt) = 142.8pt.
    assert!(
        (hello_run.x_pt - 142.8).abs() < 0.5,
        "empty numFmt=none marker must not add phantom suffix tab: expected 142.8pt, got {}",
        hello_run.x_pt
    );
}

#[test]
fn odd_page_blank_filler_uses_incoming_section_page_dimensions() {
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:sz w:val="20"/></w:rPr></w:style></w:styles>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    // Section 0: Portrait (5953 x 8391 twips). Section 1: oddPage Landscape (8391 x 5953 twips).
    // Section 0 occupies page 1 (odd), so Word inserts a blank even filler on page 2 with Section 1's landscape dimensions.
    let doc = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:sectPr><w:pgSz w:w="5953" w:h="8391"/><w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134"/></w:sectPr></w:pPr><w:r><w:t>Portrait Sec 1</w:t></w:r></w:p>
                <w:p><w:r><w:t>Landscape Sec 2</w:t></w:r></w:p>
                <w:sectPr><w:type w:val="oddPage"/><w:pgSz w:orient="landscape" w:w="8391" w:h="5953"/><w:pgMar w:top="1134" w:right="1134" w:bottom="1134" w:left="1134"/></w:sectPr>
            </w:body></w:document>"#
    );
    let pkg = crate::tests::build_test_pkg(&doc, &styles, &settings, None, None);
    let measurer = bundled_measurer();
    let layout = layout_document_full(&pkg, &measurer, None, &LayoutOptions::default())
        .expect("oddPage landscape filler layout");
    assert_eq!(layout.pages.len(), 3);
    assert!(layout.pages[0].height_pt > layout.pages[0].width_pt);
    assert!(layout.pages[1].is_blank_filler);
    assert!(
        layout.pages[1].width_pt > layout.pages[1].height_pt,
        "blank parity filler must use incoming landscape dimensions, got {}x{}",
        layout.pages[1].width_pt,
        layout.pages[1].height_pt
    );
    assert!(layout.pages[2].width_pt > layout.pages[2].height_pt);
}
