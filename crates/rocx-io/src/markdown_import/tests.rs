use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use rocx_contracts::{ImportWarningKind, PartId, ResourceLimits};
use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
use rocx_layout::{LayoutOptions, layout_document_full};
use rocx_store::{
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE,
    diff_semantic_digests, project_final_paragraph_text, semantic_digest,
};

use super::{MarkdownImporter, import_markdown_to_package};
use crate::limits::MAX_MARKDOWN_BYTES;
use crate::{
    CancellationToken, CodecCapabilities, DocumentImporter, FormatId, FormatRegistry,
    ImportOptions, IoError,
};

const TINY_PNG_BYTES: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52,
    0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4,
    0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00,
    0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE,
    0x42, 0x60, 0x82,
];

fn collect_elements<'a>(root: &'a OoxmlElement, local: &str, out: &mut Vec<&'a OoxmlElement>) {
    if root.local_name.as_ref() == local {
        out.push(root);
    }
    for child in &root.children {
        if let OoxmlNode::Element(el) = child {
            collect_elements(el, local, out);
        }
    }
}

fn collect_kind<'a>(root: &'a OoxmlElement, kind: NodeKind, out: &mut Vec<&'a OoxmlElement>) {
    if root.kind == kind {
        out.push(root);
    }
    for child in &root.children {
        if let OoxmlNode::Element(el) = child {
            collect_kind(el, kind, out);
        }
    }
}

fn paragraph_style_id(p: &OoxmlElement) -> Option<&str> {
    p.children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|e| e.is_wml("pPr"))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.is_wml("pStyle"))
        })
        .and_then(|ps| ps.wml_attr("val"))
}

fn assert_styles_and_formatting(pkg: &OoxmlPackage) {
    let doc_root = &pkg.main_part().root;
    let mut paragraphs = Vec::new();
    collect_kind(doc_root, NodeKind::Paragraph, &mut paragraphs);

    let styles: Vec<Option<&str>> = paragraphs.iter().map(|p| paragraph_style_id(p)).collect();
    for expected in [
        "Heading1",
        "Heading2",
        "Heading3",
        "Heading4",
        "Heading5",
        "Heading6",
        "Quote",
        "CodeBlock",
    ] {
        assert!(
            styles.contains(&Some(expected)),
            "missing expected style {expected} in {styles:?}"
        );
    }

    let styles_id = PartId::new("word/styles.xml").unwrap();
    let styles_part = pkg.part(&styles_id).expect("styles.xml");
    let mut style_elems = Vec::new();
    collect_elements(&styles_part.root, "style", &mut style_elems);
    let style_ids: Vec<&str> = style_elems
        .iter()
        .filter_map(|e| e.wml_attr("styleId"))
        .collect();
    for needed in [
        "Normal",
        "Heading1",
        "Heading2",
        "Heading3",
        "Heading4",
        "Heading5",
        "Heading6",
        "Quote",
        "CodeBlock",
        "Hyperlink",
    ] {
        assert!(style_ids.contains(&needed), "missing style {needed}");
    }

    let mut bolds = Vec::new();
    let mut italics = Vec::new();
    let mut strikes = Vec::new();
    let mut links = Vec::new();
    let mut num_prs = Vec::new();
    let mut footnote_refs = Vec::new();
    let mut p_bdrs = Vec::new();
    collect_elements(doc_root, "b", &mut bolds);
    collect_elements(doc_root, "i", &mut italics);
    collect_elements(doc_root, "strike", &mut strikes);
    collect_kind(doc_root, NodeKind::Hyperlink, &mut links);
    collect_elements(doc_root, "numPr", &mut num_prs);
    collect_kind(doc_root, NodeKind::NoteReference, &mut footnote_refs);
    collect_elements(doc_root, "pBdr", &mut p_bdrs);

    assert!(!bolds.is_empty());
    assert!(!italics.is_empty());
    assert!(!strikes.is_empty());
    assert_eq!(links.len(), 1);
    assert!(num_prs.len() >= 6);
    assert_eq!(footnote_refs.len(), 1);
    assert!(!p_bdrs.is_empty());

    let has_https_rel = pkg
        .relationships()
        .for_owner(Some(pkg.main_part_id()))
        .iter()
        .any(|rel| {
            rel.rel_type == REL_TYPE_HYPERLINK && rel.raw_target == "https://example.com/docs"
        });
    assert!(has_https_rel, "expected external hyperlink relationship");

    let all_para_texts: Vec<String> = paragraphs
        .iter()
        .map(|p| project_final_paragraph_text(p))
        .collect();
    assert!(all_para_texts.iter().any(|t| t.contains('\u{2611}')));
    assert!(all_para_texts.iter().any(|t| t.contains('\u{2610}')));
    assert!(
        all_para_texts
            .iter()
            .any(|t| t.contains("let a = 1;\nlet b = 2;"))
    );
}

fn assert_table_numbering_and_footnotes(pkg: &OoxmlPackage) {
    let mut tables = Vec::new();
    collect_kind(&pkg.main_part().root, NodeKind::Table, &mut tables);
    assert_eq!(tables.len(), 1);

    let mut tr_headers = Vec::new();
    let mut jcs = Vec::new();
    collect_elements(tables[0], "tblHeader", &mut tr_headers);
    collect_elements(tables[0], "jc", &mut jcs);
    assert_eq!(tr_headers.len(), 1);
    let jc_vals: Vec<&str> = jcs.iter().filter_map(|e| e.wml_attr("val")).collect();
    assert!(jc_vals.contains(&"left"));
    assert!(jc_vals.contains(&"center"));
    assert!(jc_vals.contains(&"right"));

    let num_id = PartId::new("word/numbering.xml").unwrap();
    let num_part = pkg.part(&num_id).expect("numbering.xml");
    let mut abs_nums = Vec::new();
    collect_elements(&num_part.root, "abstractNum", &mut abs_nums);
    assert!(abs_nums.len() >= 2);

    let fn_id = PartId::new("word/footnotes.xml").unwrap();
    let fn_part = pkg.part(&fn_id).expect("footnotes.xml");
    let mut fn_paras = Vec::new();
    collect_kind(&fn_part.root, NodeKind::Paragraph, &mut fn_paras);
    let fn_text: String = fn_paras
        .iter()
        .map(|p| project_final_paragraph_text(p))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(fn_text.contains("Footnote body text."));
}

#[test]
fn imports_headings_formatting_links_lists_code_quotes_tables_and_footnotes() {
    let md = "\
# Heading One
## Heading Two
### Heading Three
#### Heading Four
##### Heading Five
###### Heading Six

Paragraph with **bold**, *italic*, ~~strike~~, `inline code`, [safe link](https://example.com/docs), and footnote[^1].

- Bullet item
  - Nested bullet
- [x] Done task
- [ ] Open task

1. First ordered
   1. Nested ordered
2. Second ordered

> Quoted line

```rust
let a = 1;
let b = 2;
```

---

| Left | Center | Right |
| :--- | :----: | ----: |
| A    | B      | C     |

[^1]: Footnote body text.
";

    let registry = FormatRegistry::with_builtin_codecs();
    assert_eq!(
        registry.capabilities(&FormatId::Markdown),
        CodecCapabilities {
            can_import: true,
            can_export: true,
            lossy_import: true,
            lossy_export: true,
        }
    );

    let imported = registry
        .import_with_auto_detect(
            md.as_bytes(),
            Some("md"),
            Some("text/markdown"),
            &ImportOptions::default(),
        )
        .expect("import rich markdown");
    assert_eq!(imported.format, FormatId::Markdown);
    assert!(imported.lossy_source);
    assert!(
        imported.warnings.is_empty(),
        "clean markdown must import with zero warnings, got {:?}",
        imported.warnings
    );
    imported
        .package
        .validate_invariants()
        .expect("package invariants valid");

    let saved = imported.package.to_bytes().expect("serialize package");
    let (reopened, reopen_warnings) =
        OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen package");
    assert!(reopen_warnings.is_empty());
    assert!(
        diff_semantic_digests(
            &semantic_digest(&imported.package),
            &semantic_digest(&reopened)
        )
        .is_empty()
    );

    assert_styles_and_formatting(&imported.package);
    assert_table_numbering_and_footnotes(&imported.package);

    let measurer = ShapedTextMeasurer::new(Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly)));
    let layout = layout_document_full(
        &imported.package,
        &measurer,
        None,
        &LayoutOptions::default(),
    )
    .expect("layout imported markdown");
    assert!(!layout.pages.is_empty());
}

#[test]
fn sanitizes_links_and_blocks_remote_markdown_images() {
    let png_b64 = BASE64_STANDARD.encode(TINY_PNG_BYTES);
    let md = format!(
        "Unsafe [bad](javascript:alert(1)) and [vb](vbscript:msgbox(1)) and \
             ![pic](https://evil.example/a.png) and \
             ![unc](\\\\server\\share\\x.png) and \
             ![local](file:///C:/secret.png) and \
             ![ok](data:image/png;base64,{png_b64}) and \
             ![corrupt](data:image/png;base64,bm90LWEtcG5n)."
    );

    let res = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
        .expect("sanitized import must succeed");
    res.package
        .validate_invariants()
        .expect("valid OOXML invariants");

    let doc_root = &res.package.main_part().root;
    let mut links = Vec::new();
    let mut drawings = Vec::new();
    let mut paragraphs = Vec::new();
    collect_kind(doc_root, NodeKind::Hyperlink, &mut links);
    collect_kind(doc_root, NodeKind::Drawing, &mut drawings);
    collect_kind(doc_root, NodeKind::Paragraph, &mut paragraphs);

    assert_eq!(links.len(), 0, "unsafe links must emit zero <w:hyperlink>");
    assert_eq!(
        drawings.len(),
        1,
        "only valid inline data:image/png embeds as drawing"
    );

    let combined_text: String = paragraphs
        .iter()
        .map(|p| project_final_paragraph_text(p))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(combined_text.contains("bad"));
    assert!(combined_text.contains("vb"));
    assert!(combined_text.contains("pic"));
    assert!(combined_text.contains("unc"));
    assert!(combined_text.contains("local"));
    assert!(combined_text.contains("corrupt"));

    let media_id = PartId::new("word/media/md_img_001.png").unwrap();
    assert_eq!(res.package.raw_part(&media_id), Some(TINY_PNG_BYTES));
    assert_eq!(res.package.raw_parts().len(), 1);

    let img_rels: Vec<_> = res
        .package
        .relationships()
        .for_owner(Some(res.package.main_part_id()))
        .iter()
        .filter(|r| r.rel_type == REL_TYPE_IMAGE)
        .collect();
    assert_eq!(img_rels.len(), 1);
    assert!(
        res.warnings
            .iter()
            .filter(|w| w.kind == ImportWarningKind::Loss)
            .count()
            >= 5
    );
}

#[test]
fn enforces_markdown_element_list_table_and_cancel_limits() {
    let token = CancellationToken::new();
    token.cancel();
    let cancel_err = DocumentImporter::import(
        &MarkdownImporter,
        b"# Hello",
        &ImportOptions {
            cancel: token,
            ..ImportOptions::default()
        },
    )
    .expect_err("cancelled import must fail");
    assert_eq!(cancel_err, IoError::Cancelled);

    let utf8_err = import_markdown_to_package(&[0xFF, 0xFE, 0x80], &ImportOptions::default())
        .expect_err("invalid utf-8 must fail");
    assert!(matches!(utf8_err, IoError::Markdown(_)));

    let elem_err = import_markdown_to_package(
        b"# 1\n\n# 2\n\n# 3\n\n# 4\n",
        &ImportOptions {
            limits: ResourceLimits {
                max_markdown_elements: 2,
                ..ResourceLimits::DEFAULT
            },
            ..ImportOptions::default()
        },
    )
    .expect_err("element limit exceeded");
    assert!(matches!(elem_err, IoError::LimitExceeded(_)));

    let list_err = import_markdown_to_package(
        b"- a\n- b\n- c\n- d\n",
        &ImportOptions {
            limits: ResourceLimits {
                max_markdown_list_items: 2,
                ..ResourceLimits::DEFAULT
            },
            ..ImportOptions::default()
        },
    )
    .expect_err("list item limit exceeded");
    assert!(matches!(list_err, IoError::LimitExceeded(_)));

    let table_err = import_markdown_to_package(
        b"| A | B |\n| - | - |\n| 1 | 2 |\n| 3 | 4 |\n",
        &ImportOptions {
            limits: ResourceLimits {
                max_markdown_table_cells: 3,
                ..ResourceLimits::DEFAULT
            },
            ..ImportOptions::default()
        },
    )
    .expect_err("table cell limit exceeded");
    assert!(matches!(table_err, IoError::LimitExceeded(_)));

    let text_err = import_markdown_to_package(
        b"1234567890",
        &ImportOptions {
            limits: ResourceLimits {
                max_text_chars: 5,
                ..ResourceLimits::DEFAULT
            },
            ..ImportOptions::default()
        },
    )
    .expect_err("text char limit exceeded");
    assert!(matches!(text_err, IoError::LimitExceeded(_)));

    let oversized = vec![b'a'; MAX_MARKDOWN_BYTES + 1];
    let bytes_err = import_markdown_to_package(&oversized, &ImportOptions::default())
        .expect_err("MAX_MARKDOWN_BYTES exceeded");
    assert!(matches!(bytes_err, IoError::LimitExceeded(_)));

    let capped_warnings = import_markdown_to_package(
        b"[a](javascript:1) [b](javascript:2) [c](javascript:3) [d](javascript:4)",
        &ImportOptions {
            limits: ResourceLimits {
                max_warnings: 2,
                ..ResourceLimits::DEFAULT
            },
            ..ImportOptions::default()
        },
    )
    .expect("capped warnings still succeed");
    assert_eq!(capped_warnings.warnings.len(), 2);
    assert_eq!(
        capped_warnings.warnings[1].kind,
        ImportWarningKind::Truncated
    );
}

#[test]
fn imports_empty_markdown_and_separate_ordered_lists_and_footnote_rels() {
    for empty in [b"".as_slice(), b"   \n\n\t\n".as_slice()] {
        let res = import_markdown_to_package(empty, &ImportOptions::default())
            .expect("empty markdown valid");
        res.package.validate_invariants().expect("valid empty docx");
        assert!(res.warnings.is_empty());
    }

    let png_b64 = BASE64_STANDARD.encode(TINY_PNG_BYTES);
    let md = format!(
        "First[^note]\n\n1. One\n2. Two\n\nBreak\n\n5. Five\n6. Six\n\n\
             [^note]: See [fn link](https://example.org) ![fn img](data:image/png;base64,{png_b64})."
    );
    let res = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
        .expect("footnote rels and list restarts");
    res.package.validate_invariants().expect("valid package");
    assert!(res.warnings.is_empty());

    let fn_part_id = PartId::new("word/footnotes.xml").unwrap();
    let fn_rels = res.package.relationships().for_owner(Some(&fn_part_id));
    assert!(
        fn_rels
            .iter()
            .any(|r| r.rel_type == REL_TYPE_HYPERLINK && r.raw_target == "https://example.org")
    );
    assert!(fn_rels.iter().any(|r| r.rel_type == REL_TYPE_IMAGE));

    let num_part = res
        .package
        .part(&PartId::new("word/numbering.xml").unwrap())
        .unwrap();
    let mut overrides = Vec::new();
    collect_elements(&num_part.root, "startOverride", &mut overrides);
    let starts: Vec<&str> = overrides.iter().filter_map(|e| e.wml_attr("val")).collect();
    assert!(starts.contains(&"1"));
    assert!(starts.contains(&"5"));
}

#[test]
fn rejects_spoofed_data_image_mime_and_preserves_nested_image_alt() {
    // JPEG magic disguised as image/png + SVG data URI + nested image alt text.
    let spoofed_b64 = BASE64_STANDARD.encode([0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10]);
    let svg_b64 = BASE64_STANDARD.encode(b"<svg xmlns='http://www.w3.org/2000/svg'/>");
    let md = format!(
        "![spoof](data:image/png;base64,{spoofed_b64}) \
             ![vec](data:image/svg+xml;base64,{svg_b64}) \
             ![outer ![inner](https://evil.example/x.png)](https://evil.example/y.png)"
    );
    let res = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
        .expect("fallback on spoofed/svg images");
    res.package.validate_invariants().expect("valid package");
    assert!(res.package.raw_parts().is_empty());

    let mut paragraphs = Vec::new();
    collect_kind(
        &res.package.main_part().root,
        NodeKind::Paragraph,
        &mut paragraphs,
    );
    let text = project_final_paragraph_text(paragraphs[0]);
    assert!(text.contains("spoof"));
    assert!(text.contains("vec"));
    assert!(text.contains("outer inner"));
    assert_eq!(
        res.warnings
            .iter()
            .filter(|w| w.kind == ImportWarningKind::Loss)
            .count(),
        3
    );
}

#[test]
fn table_cells_do_not_inherit_outer_list_or_blockquote_formatting() {
    let md = "\
- | A | B |
  | - | - |
  | 1 | 2 |

> | Q1 | Q2 |
> | -- | -- |
> | X  | Y  |
";
    let res = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
        .expect("nested tables import cleanly");
    res.package.validate_invariants().expect("valid package");

    let mut tables = Vec::new();
    collect_kind(&res.package.main_part().root, NodeKind::Table, &mut tables);
    assert_eq!(tables.len(), 2);

    for tbl in tables {
        let mut num_prs = Vec::new();
        let mut inds = Vec::new();
        let mut cell_paras = Vec::new();
        collect_elements(tbl, "numPr", &mut num_prs);
        collect_elements(tbl, "ind", &mut inds);
        collect_kind(tbl, NodeKind::Paragraph, &mut cell_paras);
        assert!(
            num_prs.is_empty(),
            "table cells must not inherit outer list numPr"
        );
        assert!(
            inds.is_empty(),
            "table cells must not inherit outer list or quote indent"
        );
        assert!(
            cell_paras
                .iter()
                .all(|p| paragraph_style_id(p) != Some("Quote")),
            "table cells must not inherit Quote pStyle"
        );
    }
}

#[test]
fn nested_footnote_definition_keeps_outer_footnote_intact() {
    let md = "\
Body text[^outer].

[^outer]:
    Outer before.

    > [^inner]: Inner text.

    Outer after.
";
    let res = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
        .expect("nested footnote definition must not fail");
    res.package.validate_invariants().expect("valid package");

    let mut body_paras = Vec::new();
    collect_kind(
        &res.package.main_part().root,
        NodeKind::Paragraph,
        &mut body_paras,
    );
    let body_text: String = body_paras
        .iter()
        .map(|p| project_final_paragraph_text(p))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(body_text.contains("Body text"));
    assert!(
        !body_text.contains("Outer after."),
        "trailing block of outer footnote leaked into body: {body_text}"
    );

    let fn_part = res
        .package
        .part(&PartId::new("word/footnotes.xml").unwrap())
        .expect("footnotes.xml");
    let mut fn_paras = Vec::new();
    collect_kind(&fn_part.root, NodeKind::Paragraph, &mut fn_paras);
    let fn_text: String = fn_paras
        .iter()
        .map(|p| project_final_paragraph_text(p))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(fn_text.contains("Outer before."));
    assert!(fn_text.contains("Outer after."));
    assert!(
        res.warnings
            .iter()
            .any(|w| w.kind == ImportWarningKind::Loss && w.message.contains("nested footnote")),
        "expected Loss warning for nested footnote definition, got {:?}",
        res.warnings
    );
}

#[test]
fn coalesces_adjacent_runs_across_soft_breaks_and_escapes() {
    let md = "Hello\nworld with \\<escaped\\> and [link \\*part\\*](https://example.com).\n";
    let res = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
        .expect("coalesced markdown import");
    res.package.validate_invariants().expect("valid package");

    let mut paragraphs = Vec::new();
    collect_kind(
        &res.package.main_part().root,
        NodeKind::Paragraph,
        &mut paragraphs,
    );
    assert_eq!(paragraphs.len(), 1);
    assert_eq!(
        project_final_paragraph_text(paragraphs[0]),
        "Hello world with <escaped> and link *part*."
    );

    let mut direct_runs = Vec::new();
    for child in &paragraphs[0].children {
        if let Some(el) = child.as_element()
            && el.kind == NodeKind::Run
        {
            direct_runs.push(el);
        }
    }
    assert_eq!(
        direct_runs.len(),
        2,
        "plain text before and after hyperlink should coalesce to 2 runs, got {}",
        direct_runs.len()
    );

    let mut links = Vec::new();
    collect_kind(paragraphs[0], NodeKind::Hyperlink, &mut links);
    assert_eq!(links.len(), 1);
    let mut link_runs = Vec::new();
    collect_kind(links[0], NodeKind::Run, &mut link_runs);
    assert_eq!(
        link_runs.len(),
        1,
        "escaped text inside hyperlink should coalesce to 1 run"
    );
}

#[test]
fn multiline_html_block_and_data_uri_image_roundtrip_without_semantic_diff() {
    let gif_b64 = "R0lGODlhAQABAIAAAAAAAP///yH5BAEAAAAALAAAAAABAAEAAAIBRAA7";
    let md = format!(
        "# Embedded resources\n\n\
             ![tiny](data:image/gif;base64,{gif_b64})\n\n\
             <script>\n\
             var img = \"data:image/gif;base64,{gif_b64}\";\n\
             </script>\n"
    );

    let first =
        import_markdown_to_package(md.as_bytes(), &ImportOptions::default()).expect("first import");
    first.package.validate_invariants().expect("valid first");

    let exported = crate::export_document_to_markdown(
        &crate::ExportContext {
            package: &first.package,
            layout: None,
            fonts: None,
        },
        &crate::ExportOptions::default(),
    )
    .expect("export markdown");
    assert!(exported.media.is_empty());
    assert!(
        exported
            .markdown
            .contains(&format!("![tiny](data:image/gif;base64,{gif_b64})"))
    );

    let reloaded =
        import_markdown_to_package(exported.markdown.as_bytes(), &ImportOptions::default())
            .expect("reload exported markdown");
    reloaded
        .package
        .validate_invariants()
        .expect("valid reload");

    let diffs = diff_semantic_digests(
        &semantic_digest(&first.package),
        &semantic_digest(&reloaded.package),
    );
    assert!(
        diffs.is_empty(),
        "expected zero semantic diffs on roundtrip, got {diffs:?}"
    );
}

#[test]
fn inline_html_and_image_alt_html_preserve_text_without_trailing_newlines() {
    let md = "Before <span>mid</span> after.\n\n![alt <b>tag</b>](https://evil.example/x.png)\n";
    let res = import_markdown_to_package(md.as_bytes(), &ImportOptions::default())
        .expect("inline html import");
    res.package.validate_invariants().expect("valid package");

    let mut paragraphs = Vec::new();
    collect_kind(
        &res.package.main_part().root,
        NodeKind::Paragraph,
        &mut paragraphs,
    );
    assert_eq!(paragraphs.len(), 2);
    assert_eq!(
        project_final_paragraph_text(paragraphs[0]),
        "Before <span>mid</span> after."
    );
    assert_eq!(
        project_final_paragraph_text(paragraphs[1]),
        "alt <b>tag</b>"
    );
}
