use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use rocx_store::{
    CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES,
    CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    OPC_CONTENT_TYPES_NS, OPC_RELS_NS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES,
    REL_TYPE_HEADER, REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS,
    write_zip_deterministic,
};
use serde_json::Value;

use super::{
    REL_TYPE_ENDNOTES as LOCAL_ENDNOTES, REL_TYPE_FOOTER as LOCAL_FOOTER,
    REL_TYPE_FOOTNOTES as LOCAL_FOOTNOTES, REL_TYPE_HEADER as LOCAL_HEADER,
};
use crate::{ExitCode, run_args_with_io};

static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "rust_docx_cli_inspect_{prefix}_{}_{}",
            std::process::id(),
            seq
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn args(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

fn write_sample_docx(path: &Path) {
    let ct = format!(
        r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
    );
    let root_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
    );
    let doc_rels = format!(
        r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId4" Type="{REL_TYPE_FOOTER}" Target="footer1.xml"/><Relationship Id="rId5" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="rId6" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/></Relationships>"#
    );
    let styles = format!(
        r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="heading 1"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
            </w:styles>"#
    );
    let doc_xml = format!(
        r#"<w:document xmlns:w="{WML_NS}"><w:body>
              <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>Heading One</w:t></w:r></w:p>
              <w:p><w:r><w:rPr><w:b/></w:rPr><w:t>Body Paragraph</w:t></w:r></w:p>
              <w:tbl><w:tr><w:tc><w:p><w:r><w:t>Cell00</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>Cell01</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
              <w:p><w:r><w:t>Tail Paragraph</w:t></w:r></w:p>
            </w:body></w:document>"#
    );
    let header_xml =
        format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>HeaderText</w:t></w:r></w:p></w:hdr>"#);
    let footer_xml =
        format!(r#"<w:ftr xmlns:w="{WML_NS}"><w:p><w:r><w:t>FooterText</w:t></w:r></w:p></w:ftr>"#);
    let footnotes_xml = format!(
        r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>FootnoteText</w:t></w:r></w:p></w:footnote></w:footnotes>"#
    );
    let endnotes_xml = format!(
        r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:r><w:t>EndnoteText</w:t></w:r></w:p></w:endnote></w:endnotes>"#
    );
    let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
    let bytes = write_zip_deterministic(&[
        ("[Content_Types].xml".to_owned(), ct.as_bytes()),
        ("_rels/.rels".to_owned(), root_rels.as_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels.as_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ("word/styles.xml".to_owned(), styles.as_bytes()),
        ("word/settings.xml".to_owned(), settings.as_bytes()),
        ("word/header1.xml".to_owned(), header_xml.as_bytes()),
        ("word/footer1.xml".to_owned(), footer_xml.as_bytes()),
        ("word/footnotes.xml".to_owned(), footnotes_xml.as_bytes()),
        ("word/endnotes.xml".to_owned(), endnotes_xml.as_bytes()),
    ])
    .expect("zip bytes");
    std::fs::write(path, bytes).expect("write sample.docx");
}

fn assert_default_and_story_text(doc_str: &str) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let default_code = run_args_with_io(
        args(&["rocx-cli", "inspect", doc_str, "--json"]),
        &mut out,
        &mut err,
    );
    assert_eq!(default_code, ExitCode::Success);
    assert!(err.is_empty());
    let summary_json: Value = serde_json::from_slice(&out).expect("summary json");
    assert!(summary_json.get("summary").is_some());
    assert!(summary_json.get("text").is_none());

    out.clear();
    err.clear();
    let fn_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "inspect",
            doc_str,
            "--text",
            "--story",
            "footnotes",
            "--max-chars",
            "8",
            "--json",
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(fn_code, ExitCode::Success);
    let fn_json: Value = serde_json::from_slice(&out).expect("footnote json");
    assert_eq!(fn_json["text"]["text"], "Footnote");
    assert_eq!(fn_json["text"]["truncated"], true);

    for (story, expected) in [
        ("headers", "HeaderText"),
        ("footers", "FooterText"),
        ("endnotes", "EndnoteText"),
        ("all", "HeaderText"),
    ] {
        out.clear();
        err.clear();
        let code = run_args_with_io(
            args(&[
                "rocx-cli", "inspect", doc_str, "--text", "--story", story, "--json",
            ]),
            &mut out,
            &mut err,
        );
        assert_eq!(code, ExitCode::Success);
        let parsed: Value = serde_json::from_slice(&out).expect("story json");
        let text = parsed["text"]["text"].as_str().expect("text string");
        assert!(text.contains(expected), "story `{story}` text: `{text}`");
    }
}

fn assert_combined_and_paginated_projections(doc_str: &str) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let all_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "inspect",
            doc_str,
            "--summary",
            "--text",
            "--paragraphs",
            "--tables",
            "--outline",
            "--selection",
            "--offset",
            "1",
            "--limit",
            "1",
            "--include-runs",
            "--json",
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(all_code, ExitCode::Success);
    assert!(err.is_empty());
    let all_json: Value = serde_json::from_slice(&out).expect("combined json");
    assert!(all_json["summary"].is_object());
    assert!(all_json["text"]["text"].as_str().is_some());
    assert_eq!(
        all_json["paragraphs"]["paragraphs"]
            .as_array()
            .expect("paras")
            .len(),
        1
    );
    assert_eq!(
        all_json["paragraphs"]["paragraphs"][0]["text"],
        "Body Paragraph"
    );
    assert_eq!(
        all_json["paragraphs"]["paragraphs"][0]["runs"][0]["bold"],
        true
    );
    assert_eq!(all_json["tables"]["totalTables"], 1);
    assert_eq!(all_json["outline"]["entries"][0]["text"], "Heading One");
    assert_eq!(all_json["selection"]["isCollapsed"], true);

    out.clear();
    err.clear();
    let all_paras_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "inspect",
            doc_str,
            "--paragraphs",
            "--story",
            "all",
            "--offset",
            "5",
            "--limit",
            "2",
            "--json",
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(all_paras_code, ExitCode::Success);
    let all_paras_json: Value = serde_json::from_slice(&out).expect("all paras json");
    assert_eq!(all_paras_json["paragraphs"]["offset"], 5);
    assert_eq!(all_paras_json["paragraphs"]["totalParagraphs"], 9);
    assert_eq!(
        all_paras_json["paragraphs"]["paragraphs"][0]["text"],
        "HeaderText"
    );
    assert_eq!(
        all_paras_json["paragraphs"]["paragraphs"][1]["text"],
        "FooterText"
    );
}

fn assert_human_and_sandbox_denial(doc_str: &str) {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let human_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "inspect",
            doc_str,
            "--summary",
            "--text",
            "--paragraphs",
            "--tables",
            "--outline",
            "--selection",
        ]),
        &mut out,
        &mut err,
    );
    assert_eq!(human_code, ExitCode::Success);
    assert!(err.is_empty());
    let human = String::from_utf8(out).expect("utf8 human output");
    for section in [
        "[summary]",
        "[text]",
        "[paragraphs]",
        "[tables]",
        "[outline]",
        "[selection]",
    ] {
        assert!(human.contains(section), "missing {section}");
    }

    let mut denied_out = Vec::new();
    let mut denied_err = Vec::new();
    let denied_code = run_args_with_io(
        args(&[
            "rocx-cli",
            "inspect",
            doc_str,
            "--automation-confined",
            "--json",
        ]),
        &mut denied_out,
        &mut denied_err,
    );
    assert_eq!(denied_code, ExitCode::SecurityOrAuth);
    assert!(denied_out.is_empty());
    assert!(!denied_err.is_empty());
}

#[test]
fn inspects_summary_text_paragraphs_tables_outline_selection_and_json_cleanly() {
    assert_eq!(LOCAL_HEADER, REL_TYPE_HEADER);
    assert_eq!(LOCAL_FOOTER, REL_TYPE_FOOTER);
    assert_eq!(LOCAL_FOOTNOTES, REL_TYPE_FOOTNOTES);
    assert_eq!(LOCAL_ENDNOTES, REL_TYPE_ENDNOTES);

    let temp = TempDirGuard::new("all_projections");
    let doc_path = temp.path().join("sample.docx");
    write_sample_docx(&doc_path);
    let doc_str = doc_path.to_string_lossy().into_owned();

    assert_default_and_story_text(&doc_str);
    assert_combined_and_paginated_projections(&doc_str);
    assert_human_and_sandbox_denial(&doc_str);
}

#[test]
fn inspect_summary_omits_zotero_on_plain_doc_and_includes_on_cited_doc() {
    let temp = TempDirGuard::new("zotero_summary");
    let plain_path = temp.path().join("plain.docx");
    write_sample_docx(&plain_path);

    let mut plain_out = Vec::new();
    let mut plain_err = Vec::new();
    let code = run_args_with_io(
        args(&[
            "rocx-cli",
            "inspect",
            plain_path.to_str().unwrap(),
            "--summary",
            "--json",
        ]),
        &mut plain_out,
        &mut plain_err,
    );
    assert_eq!(code, ExitCode::Success);
    let plain_json: Value = serde_json::from_slice(&plain_out).unwrap();
    assert!(plain_json.get("zotero").is_none());

    let cited_path = temp.path().join("cited.docx");
    let mut client = rocx_api::DocxClient::new_blank(rocx_api::ApiConfig::default()).unwrap();
    client
        .execute_json(
            "zotero.insertCitation",
            serde_json::json!({
                "items": [{
                    "id": 1,
                    "uris": ["http://zotero.org/users/0/items/CLITEST1"],
                    "itemData": {
                        "id": "CLITEST1",
                        "type": "book",
                        "title": "CLI Citation Book",
                        "author": [{"family": "Hopper", "given": "Grace"}],
                        "issued": {"date-parts": [[1952]]}
                    }
                }]
            }),
        )
        .unwrap();
    client.save_as(&cited_path).unwrap();

    let mut cited_out = Vec::new();
    let mut cited_err = Vec::new();
    let code2 = run_args_with_io(
        args(&[
            "rocx-cli",
            "inspect",
            cited_path.to_str().unwrap(),
            "--summary",
            "--json",
        ]),
        &mut cited_out,
        &mut cited_err,
    );
    assert_eq!(code2, ExitCode::Success);
    let cited_json: Value = serde_json::from_slice(&cited_out).unwrap();
    assert_eq!(cited_json["zotero"]["hasPrefs"], true);
    assert_eq!(cited_json["zotero"]["citationCount"], 1);
}
