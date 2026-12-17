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

mod blocked_ref_bookmarks;
mod nested_complex_fields;
mod pageref_formatted_branch;
