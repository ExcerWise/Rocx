use rocx_contracts::{CommandId, ControlErrorCode, ResourceLimits};
use rocx_layout::CaretPosition;
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES,
    CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlElement, OoxmlNode, OoxmlPackage, REL_TYPE_COMMENTS,
    REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK, REL_TYPE_OFFICE_DOCUMENT,
    REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, StoryScope, WML_NS, project_final_paragraph_text,
    write_zip_deterministic,
};
use serde_json::json;

use super::{extract_d8_from_rpr, parse_symbol_codepoint, step_relative_index};
use crate::commands::{CommandOutcome, CommandRequest};
use crate::error::CommandError;
use crate::selection::DocumentSelection;
use crate::session::{EditorSession, SessionConfig};

fn cmd(name: &str) -> CommandId {
    CommandId::new(name).expect("valid command id")
}

fn exec(
    session: &mut EditorSession,
    name: &str,
    params: serde_json::Value,
) -> Result<CommandOutcome, CommandError> {
    session.execute_command(CommandRequest::new(cmd(name), params))
}

fn blank_session() -> EditorSession {
    EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
        .expect("session")
}

fn para_texts(session: &EditorSession) -> Vec<String> {
    let part = session.package().main_part();
    session
        .store()
        .body()
        .index()
        .paragraphs()
        .iter()
        .map(|&pid| {
            let p = rocx_store::ops::find_element_in_part(part, pid).expect("para");
            project_final_paragraph_text(p)
        })
        .collect()
}

#[test]
fn insert_split_delete_tabs_breaks_and_undo_redo_cover_boundaries() {
    let mut s = blank_session();
    assert!(!s.can_execute(&cmd("edit.undo")).enabled);
    assert!(!s.can_execute(&cmd("edit.redo")).enabled);
    let empty_undo = exec(&mut s, "edit.undo", json!({})).expect("empty undo noop");
    assert!(!empty_undo.changed);

    assert_eq!(
        exec(&mut s, "edit.insertText", json!({}))
            .unwrap_err()
            .control_error_code(),
        ControlErrorCode::BadRequest
    );
    // deleteBackward at document start is a safe no-op.
    exec(&mut s, "edit.deleteBackward", json!({})).expect("noop back at start");
    exec(&mut s, "edit.deleteForward", json!({})).expect("noop fwd at end");

    exec(&mut s, "edit.insertText", json!({ "text": "alpha beta" })).unwrap();
    exec(&mut s, "edit.insertTab", json!({})).unwrap();
    exec(&mut s, "edit.insertHardBreak", json!({})).unwrap();
    exec(&mut s, "edit.insertText", json!({ "text": "gamma" })).unwrap();
    exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
    exec(&mut s, "edit.insertPageBreak", json!({})).unwrap();
    exec(&mut s, "edit.insertText", json!({ "text": "second" })).unwrap();
    assert_eq!(para_texts(&s).len(), 2);

    exec(&mut s, "edit.deleteBackward", json!({ "unit": "word" })).unwrap();
    exec(
        &mut s,
        "edit.moveCaret",
        json!({ "unit": "document", "direction": "start" }),
    )
    .unwrap();
    exec(&mut s, "edit.deleteForward", json!({ "unit": "word" })).unwrap();
    assert!(exec(&mut s, "edit.deleteBackward", json!({ "unit": "invalid" })).is_err());

    exec(&mut s, "edit.selectAll", json!({})).unwrap();
    exec(&mut s, "edit.deleteBackward", json!({})).unwrap();
    exec(&mut s, "edit.undo", json!({})).unwrap();
    exec(&mut s, "edit.redo", json!({})).unwrap();
}

#[test]
fn move_caret_and_format_painter_cover_directions_and_sticky_mode() {
    let mut s = blank_session();
    exec(
        &mut s,
        "edit.insertText",
        json!({ "text": "First word second" }),
    )
    .unwrap();
    exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
    exec(&mut s, "edit.insertText", json!({ "text": "Line two" })).unwrap();
    let pids = s.store().body().index().paragraphs().to_vec();
    let part_id = s.package().main_part_id().clone();
    s.set_selection(
        DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: pids[0],
                utf16_offset: 0,
            },
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: pids[0],
                utf16_offset: 5,
            },
        )
        .unwrap(),
    )
    .unwrap();
    exec(&mut s, "text.bold", json!({ "value": true })).unwrap();

    assert!(!s.can_execute(&cmd("edit.formatPainterApply")).enabled);
    exec(
        &mut s,
        "edit.formatPainterToggle",
        json!({ "sticky": true }),
    )
    .unwrap();
    assert!(s.can_execute(&cmd("edit.formatPainterApply")).enabled);

    exec(
        &mut s,
        "edit.moveCaret",
        json!({ "unit": "word", "direction": "forward", "extend": true }),
    )
    .unwrap();
    exec(&mut s, "edit.formatPainterApply", json!({})).unwrap();
    assert!(s.can_execute(&cmd("edit.formatPainterApply")).enabled);
    exec(&mut s, "edit.formatPainterToggle", json!({})).unwrap();
    assert!(!s.can_execute(&cmd("edit.formatPainterApply")).enabled);

    for (unit, dir) in [
        ("char", "forward"),
        ("char", "backward"),
        ("line", "down"),
        ("line", "up"),
        ("paragraph", "forward"),
        ("paragraph", "backward"),
        ("document", "end"),
        ("document", "start"),
    ] {
        exec(
            &mut s,
            "edit.moveCaret",
            json!({ "unit": unit, "direction": dir, "extend": false }),
        )
        .unwrap();
    }
    assert!(
        exec(
            &mut s,
            "edit.moveCaret",
            json!({ "unit": "char", "direction": "sideways" })
        )
        .is_err()
    );
    assert!(
        exec(
            &mut s,
            "edit.moveCaret",
            json!({ "unit": "chapter", "direction": "forward" })
        )
        .is_err()
    );
}

#[test]
fn ime_lifecycle_and_extract_d8_from_rpr_cover_edge_cases() {
    let mut s = blank_session();
    assert!(exec(&mut s, "ime.update", json!({ "text": "x" })).is_err());
    exec(&mut s, "ime.start", json!({})).unwrap();
    exec(
        &mut s,
        "ime.update",
        json!({ "text": "ni", "cursorUtf16": 2 }),
    )
    .unwrap();
    exec(&mut s, "ime.cancel", json!({})).unwrap();
    assert!(!s.ime().is_active());

    exec(&mut s, "ime.start", json!({})).unwrap();
    exec(&mut s, "ime.commit", json!({ "text": "你好" })).unwrap();
    assert_eq!(para_texts(&s), vec!["你好".to_owned()]);
    exec(&mut s, "ime.start", json!({})).unwrap();
    exec(&mut s, "ime.commit", json!({})).unwrap();

    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:x="urn:custom">
              <w:body>
                <w:p><w:r><w:rPr><w:b/><w:color w:val="112233"/><w:sz w:val="28"/><x:customTag w:val="skip"/><w:nonStandard w:val="drop"/></w:rPr><w:t>Styled</w:t></w:r></w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#
    );
    let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;

    fn find_first_rpr(el: &OoxmlElement) -> Option<&OoxmlElement> {
        if el.is_wml("rPr") {
            return Some(el);
        }
        for ch in &el.children {
            if let OoxmlNode::Element(ce) = ch
                && let Some(found) = find_first_rpr(ce)
            {
                return Some(found);
            }
        }
        None
    }

    let rpr = find_first_rpr(&pkg.main_part().root).expect("rPr");
    let props = extract_d8_from_rpr(rpr);
    let names: Vec<&str> = props.iter().map(|p| p.local_name.as_str()).collect();
    assert_eq!(names, vec!["b", "color", "sz"]);
}

#[test]
fn insert_symbol_with_font_preserves_existing_run_d8_formatting() {
    let mut s = blank_session();
    exec(&mut s, "edit.insertText", json!({ "text": "Alpha" })).unwrap();
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "anchorOffset": 0, "focusOffset": 5 }),
    )
    .unwrap();
    exec(&mut s, "text.bold", json!({})).unwrap();
    exec(&mut s, "text.italic", json!({})).unwrap();
    exec(&mut s, "text.fontSize", json!({ "sizePt": 16 })).unwrap();
    exec(&mut s, "text.color", json!({ "color": "C00000" })).unwrap();
    exec(&mut s, "text.fontFamily", json!({ "family": "Georgia" })).unwrap();

    // Collapse caret inside the formatted run so pending_run_props is cleared.
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "anchorOffset": 2, "focusOffset": 2 }),
    )
    .unwrap();
    assert!(s.pending_run_props().is_none());

    exec(
        &mut s,
        "insert.symbol",
        json!({ "symbol": "§", "font": "Symbol" }),
    )
    .unwrap();

    let part = s.package().main_part();
    let p0 = s.store().body().index().paragraphs()[0];
    let para = rocx_store::ops::find_element_in_part(part, p0).expect("p0");
    let props = super::super::formatting::extract_run_d8_props_at_offset(para, 2);
    let has = |name: &str| props.iter().any(|p| p.local_name == name);
    assert!(has("b"), "expected bold preserved, got {props:?}");
    assert!(has("i"), "expected italic preserved, got {props:?}");
    assert!(
        props
            .iter()
            .any(|p| p.local_name == "sz"
                && p.attributes.get("val").map(String::as_str) == Some("32")),
        "expected sz=32 preserved, got {props:?}"
    );
    assert!(
        props.iter().any(|p| p.local_name == "color"
            && p.attributes.get("val").map(String::as_str) == Some("C00000")),
        "expected color=C00000 preserved, got {props:?}"
    );
    assert!(
        props.iter().any(|p| {
            p.local_name == "rFonts"
                && p.attributes.get("ascii").map(String::as_str) == Some("Symbol")
        }),
        "expected rFonts=Symbol applied, got {props:?}"
    );
}

#[test]
fn nav_goto_relative_stepping_does_not_skip_targets() {
    let mut s = blank_session();
    for (idx, txt) in ["P0", "H1", "P2", "H2", "P4"].iter().enumerate() {
        if idx > 0 {
            exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
        }
        exec(&mut s, "edit.insertText", json!({ "text": txt })).unwrap();
    }
    let pids = s.store().body().index().paragraphs().to_vec();
    assert_eq!(pids.len(), 5);
    for h_idx in [1usize, 3usize] {
        exec(
            &mut s,
            "doc.setSelection",
            json!({ "paragraphIndex": h_idx, "anchorOffset": 0 }),
        )
        .unwrap();
        exec(&mut s, "outline.promote", json!({})).unwrap();
    }

    // Caret at P0 (before all headings): next / +1 must hit H1 (pids[1]), not skip to H2.
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "paragraphIndex": 0, "anchorOffset": 0 }),
    )
    .unwrap();
    let next_from_p0 = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "heading", "direction": "next" }),
    )
    .unwrap();
    assert_eq!(next_from_p0.data["paragraphId"], pids[1].0);

    // From H1 (pids[1]): next must advance to H2 (pids[3]).
    let next_from_h1 = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "heading", "direction": "next" }),
    )
    .unwrap();
    assert_eq!(next_from_h1.data["paragraphId"], pids[3].0);

    // From P0 with +2: must land on H2 (pids[3]).
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "paragraphIndex": 0, "anchorOffset": 0 }),
    )
    .unwrap();
    let plus2 = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "heading", "value": "+2" }),
    )
    .unwrap();
    assert_eq!(plus2.data["paragraphId"], pids[3].0);

    // From P2 (between H1 and H2): next -> H2, prev -> H1.
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "paragraphIndex": 2, "anchorOffset": 0 }),
    )
    .unwrap();
    let next_from_p2 = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "heading", "direction": "next" }),
    )
    .unwrap();
    assert_eq!(next_from_p2.data["paragraphId"], pids[3].0);
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "paragraphIndex": 2, "anchorOffset": 0 }),
    )
    .unwrap();
    let prev_from_p2 = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "heading", "direction": "prev" }),
    )
    .unwrap();
    assert_eq!(prev_from_p2.data["paragraphId"], pids[1].0);

    // From P4 (after all headings): prev / -1 must hit H2 (pids[3]), not skip to H1.
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "paragraphIndex": 4, "anchorOffset": 0 }),
    )
    .unwrap();
    let prev_from_p4 = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "heading", "direction": "prev" }),
    )
    .unwrap();
    assert_eq!(prev_from_p4.data["paragraphId"], pids[3].0);

    // From H2 (pids[3]): prev must step back to H1 (pids[1]).
    let prev_from_h2 = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "heading", "direction": "prev" }),
    )
    .unwrap();
    assert_eq!(prev_from_h2.data["paragraphId"], pids[1].0);

    // From P4 with -2: must land on H1 (pids[1]).
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "paragraphIndex": 4, "anchorOffset": 0 }),
    )
    .unwrap();
    let minus2 = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "heading", "value": "-2" }),
    )
    .unwrap();
    assert_eq!(minus2.data["paragraphId"], pids[1].0);

    // +0 stays on current/nearest target, and clamping works at both ends.
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "paragraphIndex": 1, "anchorOffset": 0 }),
    )
    .unwrap();
    let stay = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "heading", "value": "+0" }),
    )
    .unwrap();
    assert_eq!(stay.data["paragraphId"], pids[1].0);
    let prev_clamp = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "heading", "direction": "prev" }),
    )
    .unwrap();
    assert_eq!(prev_clamp.data["paragraphId"], pids[1].0);
    let next_clamp = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "heading", "value": "+99" }),
    )
    .unwrap();
    assert_eq!(next_clamp.data["paragraphId"], pids[3].0);
}

#[test]
fn insert_symbol_covers_codepoint_font_replace_selection_and_validation() {
    assert_eq!(parse_symbol_codepoint(&json!(167)).unwrap(), "§");
    assert_eq!(parse_symbol_codepoint(&json!("U+00A7")).unwrap(), "§");
    assert_eq!(parse_symbol_codepoint(&json!("u+03b1")).unwrap(), "α");
    assert_eq!(parse_symbol_codepoint(&json!("0x00B6")).unwrap(), "¶");
    assert_eq!(parse_symbol_codepoint(&json!("0X20AC")).unwrap(), "€");
    assert_eq!(parse_symbol_codepoint(&json!("2122")).unwrap(), "™");
    for bad_cp in [
        json!(-1),
        json!(1.5),
        json!(true),
        json!("ZZZZ"),
        json!("D800"),
        json!(0),
        json!("U+000A"),
        json!(0x11_0000),
        json!("U+FFFF"),
    ] {
        assert!(parse_symbol_codepoint(&bad_cp).is_err());
    }

    let mut s = blank_session();
    exec(&mut s, "edit.insertText", json!({ "text": "Alpha" })).unwrap();
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "anchorOffset": 1, "focusOffset": 4 }),
    )
    .unwrap();
    exec(
        &mut s,
        "insert.symbol",
        json!({ "codePoint": "U+00A7", "replaceSelection": false }),
    )
    .unwrap();
    assert_eq!(para_texts(&s), vec!["A§lpha".to_owned()]);

    exec(
        &mut s,
        "doc.setSelection",
        json!({ "anchorOffset": 1, "focusOffset": 5 }),
    )
    .unwrap();
    exec(&mut s, "insert.symbol", json!({ "codePoint": 8364 })).unwrap();
    assert_eq!(para_texts(&s), vec!["A€a".to_owned()]);

    // Preserves pending_run_props when font is supplied.
    exec(&mut s, "text.bold", json!({})).unwrap();
    assert!(s.pending_run_props().is_some());
    exec(
        &mut s,
        "insert.symbol",
        json!({ "text": "©", "symbol": "©", "font": "Wingdings" }),
    )
    .unwrap();
    let part = s.package().main_part();
    let p0 = s.store().body().index().paragraphs()[0];
    let para = rocx_store::ops::find_element_in_part(part, p0).expect("p0");
    let props = super::super::formatting::extract_run_d8_props_at_offset(para, 2);
    assert!(props.iter().any(|p| p.local_name == "b"));
    assert!(props.iter().any(|p| {
        p.local_name == "rFonts"
            && p.attributes.get("ascii").map(String::as_str) == Some("Wingdings")
    }));

    // Replacing non-collapsed bold selection with font preserves bold.
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "anchorOffset": 2, "focusOffset": 3 }),
    )
    .unwrap();
    exec(
        &mut s,
        "insert.symbol",
        json!({ "symbol": "®", "font": "Symbol" }),
    )
    .unwrap();
    let para_after =
        rocx_store::ops::find_element_in_part(s.package().main_part(), p0).expect("p0");
    let rep_props = super::super::formatting::extract_run_d8_props_at_offset(para_after, 2);
    assert!(rep_props.iter().any(|p| p.local_name == "b"));
    assert!(rep_props.iter().any(|p| {
        p.local_name == "rFonts" && p.attributes.get("ascii").map(String::as_str) == Some("Symbol")
    }));

    let too_long_font = "F".repeat(257);
    for bad in [
        json!({}),
        json!({ "symbol": "" }),
        json!({ "symbol": "a".repeat(17) }),
        json!({ "symbol": "a\nb" }),
        json!({ "symbol": "\u{FFFE}" }),
        json!({ "symbol": "a", "text": "b" }),
        json!({ "symbol": "§", "font": "" }),
        json!({ "symbol": "§", "font": "   " }),
        json!({ "symbol": "§", "font": too_long_font }),
        json!({ "symbol": "§", "font": "Bad\u{0007}Font" }),
        json!({ "symbol": "§", "unknown": true }),
    ] {
        assert!(exec(&mut s, "insert.symbol", bad).is_err());
    }
}

#[test]
fn step_relative_index_clamps_bounds() {
    assert_eq!(step_relative_index(0, 5, 0), 0);
    assert_eq!(step_relative_index(0, 5, 1), 1);
    assert_eq!(step_relative_index(2, 5, 10), 4);
    assert_eq!(step_relative_index(2, 5, -1), 1);
    assert_eq!(step_relative_index(1, 5, -10), 0);
    assert_eq!(step_relative_index(0, 1, 1), 0);
    assert_eq!(step_relative_index(2, 5, isize::MAX), 4);
    assert_eq!(step_relative_index(2, 5, isize::MIN), 0);
}

fn build_rich_goto_session() -> EditorSession {
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:bookmarkStart w:id="0" w:name="_GoBack"/><w:bookmarkEnd w:id="0"/><w:bookmarkStart w:id="1" w:name="BmOne"/><w:r><w:t>Heading One</w:t></w:r><w:bookmarkEnd w:id="1"/></w:p>
                <w:p><w:r><w:t>Ref </w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r><w:hyperlink r:id="rId6"><w:r><w:t>Ext</w:t></w:r></w:hyperlink><w:fldSimple w:instr=" PAGE "><w:r><w:t>1</w:t></w:r></w:fldSimple></w:p>
                <w:p><w:pPr><w:outlineLvl w:val="9"/><w:sectPr><w:type w:val="continuous"/></w:sectPr></w:pPr><w:commentRangeStart w:id="1"/><w:r><w:t>Body text</w:t></w:r><w:commentRangeEnd w:id="1"/><w:r><w:commentReference w:id="1"/></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:pPr><w:outlineLvl w:val="1"/></w:pPr><w:bookmarkStart w:id="2" w:name="BmTwo"/><w:r><w:t>Heading Two</w:t></w:r><w:bookmarkEnd w:id="2"/></w:p>
                <w:p><w:r><w:t>More </w:t></w:r><w:r><w:footnoteReference w:id="2"/></w:r><w:r><w:endnoteReference w:id="2"/></w:r><w:hyperlink w:anchor="BmOne"><w:r><w:t>Anchor</w:t></w:r></w:hyperlink><w:r><w:fldChar w:fldCharType="begin"/></w:r><w:r><w:instrText> DATE </w:instrText></w:r><w:r><w:fldChar w:fldCharType="separate"/></w:r><w:r><w:t>Today</w:t></w:r><w:r><w:fldChar w:fldCharType="end"/></w:r></w:p>
                <w:p><w:r><w:commentReference w:id="2"/></w:r><w:r><w:t>Tail paragraph with enough words for wrapping across multiple layout lines when narrow margins apply</w:t></w:r></w:p>
                <w:sectPr/>
              </w:body>
            </w:document>"#
    );
    let styles_xml = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
    );
    let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>Fn1</w:t></w:r></w:p></w:footnote><w:footnote w:id="2"><w:p><w:r><w:t>Fn2</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:r><w:t>En1</w:t></w:r></w:p></w:endnote><w:endnote w:id="2"><w:p><w:r><w:t>En2</w:t></w:r></w:p></w:endnote></w:endnotes>"#
    );
    let comments_xml = format!(
        r#"<w:comments xmlns:w="{WML_NS}"><w:comment w:id="1" w:author="Alice"><w:p><w:r><w:t>C1</w:t></w:r></w:p></w:comment><w:comment w:id="2" w:author="Bob"><w:p><w:r><w:t>C2</w:t></w:r></w:p></w:comment></w:comments>"#
    );
    let ct = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/><Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/></Types>"#
    );
    let root_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rId4" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/><Relationship Id="rId5" Type="{REL_TYPE_COMMENTS}" Target="comments.xml"/><Relationship Id="rId6" Type="{REL_TYPE_HYPERLINK}" Target="https://example.com" TargetMode="External"/></Relationships>"#
    );
    let zip = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.as_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
        ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
        ("word/comments.xml".to_owned(), comments_xml.as_bytes()),
    ])
    .unwrap();
    let pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
        .unwrap()
        .0;
    let mut s = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
    let pids = s.store().body().index().paragraphs().to_vec();
    let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
    for idx in [1usize, 4usize] {
        exec(
            &mut s,
            "doc.setSelection",
            json!({ "paragraphIndex": idx, "anchorOffset": 0 }),
        )
        .unwrap();
        exec(
                &mut s,
                "image.insert",
                json!({ "bytesBase64": png_b64, "contentType": "image/png", "name": format!("Img{idx}") }),
            )
            .unwrap();
    }
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "nodeId": pids[1].0, "anchorOffset": 0 }),
    )
    .unwrap();
    exec(
        &mut s,
        "table.insert",
        json!({ "rows": 1, "cols": 1, "insertAfter": true }),
    )
    .unwrap();
    exec(
        &mut s,
        "doc.setSelection",
        json!({ "nodeId": pids[4].0, "anchorOffset": 0 }),
    )
    .unwrap();
    exec(
        &mut s,
        "table.insert",
        json!({ "rows": 1, "cols": 1, "insertAfter": true }),
    )
    .unwrap();
    s
}

fn assert_goto_pair(
    s: &mut EditorSession,
    kind: &str,
    first_pid: u64,
    second_pid: u64,
    start_pid: u64,
) {
    exec(
        s,
        "doc.setSelection",
        json!({ "nodeId": start_pid, "anchorOffset": 0 }),
    )
    .unwrap();
    let abs1 = exec(s, "nav.goTo", json!({ "kind": kind, "value": 1 })).unwrap();
    assert_eq!(abs1.data["paragraphId"], first_pid, "{kind} #1");
    let next = exec(s, "nav.goTo", json!({ "kind": kind, "direction": "next" })).unwrap();
    assert_eq!(next.data["paragraphId"], second_pid, "{kind} next");
    let prev = exec(s, "nav.goTo", json!({ "kind": kind, "direction": "prev" })).unwrap();
    assert_eq!(prev.data["paragraphId"], first_pid, "{kind} prev");
    let abs2 = exec(s, "nav.goTo", json!({ "target": kind, "value": "2" })).unwrap();
    assert_eq!(abs2.data["paragraphId"], second_pid, "{kind} #2");
    assert!(exec(s, "nav.goTo", json!({ "kind": kind, "value": 99 })).is_err());
    assert!(exec(s, "nav.goTo", json!({ "kind": kind, "name": "x" })).is_err());
}

#[test]
fn nav_goto_all_inventory_kinds_and_selector_errors() {
    let mut s = build_rich_goto_session();
    let objs = exec(&mut s, "doc.listObjects", json!({})).unwrap();
    let first_pid = |cat: &str| objs.data[cat][0]["paragraphId"].as_u64().unwrap();
    let second_pid = |cat: &str| objs.data[cat][1]["paragraphId"].as_u64().unwrap();
    let first_ref = |cat: &str| objs.data[cat][0]["refParagraphId"].as_u64().unwrap();
    let second_ref = |cat: &str| objs.data[cat][1]["refParagraphId"].as_u64().unwrap();
    let p0 = s.store().body().index().paragraphs()[0].0;

    for (kind, f_pid, s_pid) in [
        ("section", first_pid("sections"), second_pid("sections")),
        ("table", first_pid("tables"), second_pid("tables")),
        ("graphic", first_pid("images"), second_pid("images")),
        ("image", first_pid("images"), second_pid("images")),
        ("footnote", first_ref("footnotes"), second_ref("footnotes")),
        ("endnote", first_ref("endnotes"), second_ref("endnotes")),
        ("comment", first_pid("comments"), second_pid("comments")),
        (
            "hyperlink",
            first_pid("hyperlinks"),
            second_pid("hyperlinks"),
        ),
        ("field", first_pid("fields"), second_pid("fields")),
        ("heading", first_pid("bookmarks"), second_pid("bookmarks")),
        (
            "paragraph",
            s.store().body().index().paragraphs()[0].0,
            s.store().body().index().paragraphs()[1].0,
        ),
    ] {
        assert_goto_pair(&mut s, kind, f_pid, s_pid, p0);
    }

    // Bookmark by exact name, case-insensitive, #prefix, relative, and absolute.
    let bm1 = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "bookmark", "name": "#BmOne" }),
    )
    .unwrap();
    assert_eq!(bm1.data["paragraphId"], first_pid("bookmarks"));
    let bm2 = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "bookmark", "value": "bmtwo" }),
    )
    .unwrap();
    assert_eq!(bm2.data["paragraphId"], second_pid("bookmarks"));
    let bm_prev = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "bookmark", "direction": "previous" }),
    )
    .unwrap();
    assert_eq!(bm_prev.data["paragraphId"], first_pid("bookmarks"));
    let bm_next = exec(&mut s, "nav.goTo", json!({ "kind": "bookmark" })).unwrap();
    assert_eq!(bm_next.data["paragraphId"], second_pid("bookmarks"));

    for bad in [
        json!({}),
        json!({ "kind": "page", "target": "line" }),
        json!({ "kind": "widget" }),
        json!({ "kind": "heading", "direction": "sideways" }),
        json!({ "kind": "heading", "value": 0 }),
        json!({ "kind": "heading", "value": "0" }),
        json!({ "kind": "heading", "value": "" }),
        json!({ "kind": "heading", "value": "+bad" }),
        json!({ "kind": "heading", "value": "abc" }),
        json!({ "kind": "heading", "value": true }),
        json!({ "kind": "bookmark", "name": "   " }),
        json!({ "kind": "bookmark", "value": "#" }),
        json!({ "kind": "bookmark", "name": "MissingMark" }),
        json!({ "paragraphId": 999_999 }),
    ] {
        assert!(exec(&mut s, "nav.goTo", bad).is_err());
    }
}

#[test]
fn nav_goto_page_line_and_direct_paragraph_cover_edges() {
    let mut s = blank_session();
    exec(
        &mut s,
        "edit.insertText",
        json!({ "text": "PageOneLineOne" }),
    )
    .unwrap();
    exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
    exec(&mut s, "edit.insertText", json!({ "text": "LineTwo" })).unwrap();
    exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
    exec(&mut s, "edit.insertPageBreak", json!({})).unwrap();
    exec(&mut s, "edit.splitParagraph", json!({})).unwrap();
    exec(&mut s, "edit.insertText", json!({ "text": "PageTwoLine" })).unwrap();
    exec(
        &mut s,
        "table.insert",
        json!({ "rows": 1, "cols": 1, "insertAfter": true }),
    )
    .unwrap();

    let pids = s.store().body().index().paragraphs().to_vec();
    let direct = exec(
        &mut s,
        "nav.goTo",
        json!({ "paragraphId": pids[1].0, "utf16Offset": 999 }),
    )
    .unwrap();
    assert_eq!(direct.data["paragraphId"], pids[1].0);
    assert_eq!(direct.data["utf16Offset"], 7);

    let p1 = exec(&mut s, "nav.goTo", json!({ "kind": "page", "value": 1 })).unwrap();
    assert_eq!(p1.data["pageIndex"], 0);
    let p2 = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "page", "direction": "next" }),
    )
    .unwrap();
    assert_eq!(p2.data["pageIndex"], 1);
    let p_back = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "page", "direction": "prev" }),
    )
    .unwrap();
    assert_eq!(p_back.data["pageIndex"], 0);

    let l1 = exec(&mut s, "nav.goTo", json!({ "kind": "line", "value": 1 })).unwrap();
    assert_eq!(l1.data["paragraphId"], pids[0].0);
    let l2 = exec(
        &mut s,
        "nav.goTo",
        json!({ "kind": "line", "direction": "next" }),
    )
    .unwrap();
    assert_eq!(l2.data["paragraphId"], pids[1].0);
    let l_prev = exec(&mut s, "nav.goTo", json!({ "kind": "line", "value": "-1" })).unwrap();
    assert_eq!(l_prev.data["paragraphId"], pids[0].0);

    for bad in [
        json!({ "kind": "page", "value": 99 }),
        json!({ "kind": "page", "name": "x" }),
        json!({ "kind": "line", "value": 999 }),
        json!({ "kind": "line", "name": "x" }),
    ] {
        assert!(exec(&mut s, "nav.goTo", bad).is_err());
    }

    let empty = blank_session();
    let mut empty_mut = empty;
    for kind in ["table", "bookmark", "footnote", "heading"] {
        assert!(exec(&mut empty_mut, "nav.goTo", json!({ "kind": kind })).is_err());
    }
}

#[test]
fn split_paragraph_applies_next_style_at_paragraph_end_in_normal_and_tracked_modes() {
    use rocx_contracts::NodeId;
    use rocx_store::ops::find_element_in_part;

    use crate::commands::formatting;

    let mut s = blank_session();
    for (id, name) in [("Heading1", "Heading 1"), ("Heading2", "Heading 2")] {
        exec(
            &mut s,
            "style.create",
            json!({
                "styleId": id,
                "name": name,
                "type": "paragraph",
                "basedOn": "Normal",
                "next": "Normal"
            }),
        )
        .expect("create heading style");
    }
    let part_id = s.ordered_selection().start.part_id.clone();
    let p0 = s.ordered_selection().start.paragraph_id;
    exec(&mut s, "style.apply", json!({ "styleId": "Heading1" })).expect("apply Heading1");
    exec(&mut s, "edit.insertText", json!({ "text": "Title" })).expect("insert title");

    // Split in the middle of Heading1 keeps Heading1 on the tail paragraph.
    s.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p0,
            utf16_offset: 2,
        },
    ))
    .unwrap();
    let mid_res = exec(&mut s, "edit.splitParagraph", json!({})).expect("split mid");
    let mid_tail = NodeId(mid_res.data["paragraphId"].as_u64().unwrap());
    let mid_tail_el = find_element_in_part(s.package().main_part(), mid_tail).expect("mid tail");
    let mid_style = formatting::extract_paragraph_d8(mid_tail_el)
        .into_iter()
        .find(|p| p.local_name == "pStyle")
        .and_then(|p| p.attributes.get("val").cloned());
    assert_eq!(mid_style.as_deref(), Some("Heading1"));

    // Split at the end of Heading1 switches the new tail paragraph to w:next ("Normal").
    s.set_selection(DocumentSelection::collapsed(
        StoryScope::Body,
        CaretPosition {
            part_id: part_id.clone(),
            paragraph_id: p0,
            utf16_offset: 2,
        },
    ))
    .unwrap();
    let end_res = exec(&mut s, "edit.splitParagraph", json!({})).expect("split end");
    let end_tail = NodeId(end_res.data["paragraphId"].as_u64().unwrap());
    let end_tail_el = find_element_in_part(s.package().main_part(), end_tail).expect("end tail");
    let end_style = formatting::extract_paragraph_d8(end_tail_el)
        .into_iter()
        .find(|p| p.local_name == "pStyle")
        .and_then(|p| p.attributes.get("val").cloned());
    assert_eq!(end_style.as_deref(), Some("Normal"));

    // Explicit tailStyleId still overrides w:next.
    exec(&mut s, "edit.insertText", json!({ "text": "Body" })).expect("insert body");
    let override_res = exec(
        &mut s,
        "edit.splitParagraph",
        json!({ "tailStyleId": "Heading2" }),
    )
    .expect("split override");
    let ov_tail = NodeId(override_res.data["paragraphId"].as_u64().unwrap());
    let ov_tail_el = find_element_in_part(s.package().main_part(), ov_tail).expect("ov tail");
    let ov_style = formatting::extract_paragraph_d8(ov_tail_el)
        .into_iter()
        .find(|p| p.local_name == "pStyle")
        .and_then(|p| p.attributes.get("val").cloned());
    assert_eq!(ov_style.as_deref(), Some("Heading2"));

    // Tracked-changes mode also applies w:next when splitting at paragraph end.
    let p_h1 = NodeId(override_res.data["paragraphId"].as_u64().unwrap());
    exec(&mut s, "style.apply", json!({ "styleId": "Heading1" })).expect("reapply Heading1");
    exec(&mut s, "edit.insertText", json!({ "text": "Tracked" })).expect("insert tracked");
    exec(&mut s, "review.toggleTrackChanges", json!({})).expect("track on");
    let tracked_res = exec(&mut s, "edit.splitParagraph", json!({})).expect("split tracked");
    let tracked_tail = NodeId(tracked_res.data["paragraphId"].as_u64().unwrap());
    assert_ne!(tracked_tail, p_h1);
    let tracked_el =
        find_element_in_part(s.package().main_part(), tracked_tail).expect("tracked tail");
    let tracked_style = formatting::extract_paragraph_d8(tracked_el)
        .into_iter()
        .find(|p| p.local_name == "pStyle")
        .and_then(|p| p.attributes.get("val").cloned());
    assert_eq!(tracked_style.as_deref(), Some("Normal"));
}

mod delete_selected_drawing;
