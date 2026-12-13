//! OOXML package assembly for decoded binary `.doc` stories, tables, lists, notes, and media.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rocx_contracts::{ImportWarning, ImportWarningKind, ResourceLimits, sanitize_hyperlink_url};
use rocx_store::{
    CONTENT_TYPE_COMMENTS, CONTENT_TYPE_CORE_PROPERTIES, CONTENT_TYPE_DOCUMENT_MAIN,
    CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES, CONTENT_TYPE_HEADER,
    CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES,
    CONTENT_TYPE_XML, CP_NS, DC_NS, DRAWINGML_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage,
    PIC_NS, REL_TYPE_COMMENTS, REL_TYPE_CORE_PROPERTIES, REL_TYPE_ENDNOTES, REL_TYPE_FOOTER,
    REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, REL_TYPE_HYPERLINK, REL_TYPE_IMAGE, REL_TYPE_NUMBERING,
    REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, RELS_NS, WML_NS, WP_NS,
    WarningCollector, XSI_NS, escape_xml, escape_xml_attr, is_valid_xml_text,
    write_zip_deterministic,
};

use crate::doc::fib::WordFib;
use crate::doc::media::{DocCoreMetadata, extract_inline_image};
use crate::doc::sprm::{
    DocCharProps, DocDocumentProps, DocFormattingCatalog, DocListLevel, DocParaProps,
    DocSectionProps,
};
use crate::doc::text::{DocTextStream, decode_utf16_slice, parse_plcf};
use crate::limits::{MAX_DOC_TABLE_COLS, MAX_DOC_TABLE_ROWS};
use crate::{CancellationToken, IoError};

const XML_HEADER: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;

pub(crate) struct DocBuildInput<'a> {
    pub(crate) fib: &'a WordFib,
    pub(crate) table: &'a [u8],
    pub(crate) data_stream: &'a [u8],
    pub(crate) text: &'a DocTextStream,
    pub(crate) fmt: &'a DocFormattingCatalog,
    pub(crate) meta: &'a DocCoreMetadata,
    pub(crate) limits: &'a ResourceLimits,
    pub(crate) cancel: &'a CancellationToken,
}

#[derive(Default, Clone, Copy)]
struct ContentTypesFlags {
    has_num: bool,
    has_ftn: bool,
    has_edn: bool,
    has_cmt: bool,
    has_hdr: bool,
    has_ftr: bool,
    has_core: bool,
}

struct DocBuilderCtx<'a> {
    text: &'a DocTextStream,
    fmt: &'a DocFormattingCatalog,
    data_stream: &'a [u8],
    limits: &'a ResourceLimits,
    cancel: &'a CancellationToken,
    warnings: &'a mut WarningCollector,
    doc_rels: Vec<(String, String, String, bool)>,
    part_rels: BTreeMap<&'static str, Vec<(String, String, String, bool)>>,
    active_part: &'static str,
    media_files: Vec<(String, Vec<u8>)>,
    media_exts: BTreeSet<(&'static str, &'static str)>,
    next_rel_id: u32,
    next_img_id: u32,
    footnote_cps: BTreeMap<u32, String>,
    endnote_cps: BTreeMap<u32, String>,
    comment_cps: BTreeMap<u32, String>,
    note_seq: u32,
}

impl<'a> DocBuilderCtx<'a> {
    fn alloc_rel(&mut self, rel_type: &str, target: String, external: bool) -> String {
        self.next_rel_id = self.next_rel_id.saturating_add(1);
        let id = format!("rId{}", self.next_rel_id);
        self.doc_rels
            .push((id.clone(), rel_type.to_owned(), target, external));
        id
    }

    fn alloc_story_rel(&mut self, rel_type: &str, target: String, external: bool) -> String {
        if self.active_part == "document.xml" {
            return self.alloc_rel(rel_type, target, external);
        }
        self.next_rel_id = self.next_rel_id.saturating_add(1);
        let id = format!("rId{}", self.next_rel_id);
        self.part_rels
            .entry(self.active_part)
            .or_default()
            .push((id.clone(), rel_type.to_owned(), target, external));
        id
    }
}

#[derive(Debug, Clone)]
struct DocParagraph {
    para_props: DocParaProps,
    mark_chp: Option<DocCharProps>,
    ends_cell: bool,
    sect_pr: Option<DocSectionProps>,
    runs: Vec<DocInlineItem>,
}

struct SectionHdrFtr<'a> {
    header_rid: Option<&'a str>,
    footer_rid: Option<&'a str>,
    consumed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DocBreakKind {
    Line,
    Page,
    Column,
}

#[derive(Debug, Clone)]
enum DocInlineItem {
    Text {
        text: String,
        chp: DocCharProps,
    },
    Break(DocBreakKind),
    Tab {
        chp: DocCharProps,
    },
    Hyperlink {
        rel_id: String,
        runs: Vec<(String, DocCharProps)>,
    },
    Image {
        rel_id: String,
        width_emu: i64,
        height_emu: i64,
        pic_id: u32,
    },
    NoteRef {
        is_endnote: bool,
        id: u32,
    },
    CommentRef {
        id: u32,
    },
}

pub(crate) fn build_ooxml_from_doc(
    input: &DocBuildInput<'_>,
    warnings: &mut WarningCollector,
) -> Result<OoxmlPackage, IoError> {
    let fib = input.fib;
    let table = input.table;
    let fmt = input.fmt;
    let mut ctx = DocBuilderCtx {
        text: input.text,
        fmt,
        data_stream: input.data_stream,
        limits: input.limits,
        cancel: input.cancel,
        warnings,
        doc_rels: Vec::new(),
        part_rels: BTreeMap::new(),
        active_part: "document.xml",
        media_files: Vec::new(),
        media_exts: BTreeSet::new(),
        next_rel_id: 0,
        next_img_id: 0,
        footnote_cps: BTreeMap::new(),
        endnote_cps: BTreeMap::new(),
        comment_cps: BTreeMap::new(),
        note_seq: 0,
    };

    let footnotes_xml = extract_notes_xml(&mut ctx, fib, table, false)?;
    let endnotes_xml = extract_notes_xml(&mut ctx, fib, table, true)?;
    let comments_xml = extract_comments_xml(&mut ctx, fib, table)?;
    let (header_xml, footer_xml) = extract_header_footer_xml(&mut ctx, fib, table)?;

    let body_paras = collect_story_paragraphs(&mut ctx, 0, fib.ccp_text, true)?;

    let header_rid = header_xml
        .as_ref()
        .map(|_| ctx.alloc_rel(REL_TYPE_HEADER, "header1.xml".to_owned(), false));
    let footer_rid = footer_xml
        .as_ref()
        .map(|_| ctx.alloc_rel(REL_TYPE_FOOTER, "footer1.xml".to_owned(), false));

    let mut sec_hdr_ftr = SectionHdrFtr {
        header_rid: header_rid.as_deref(),
        footer_rid: footer_rid.as_deref(),
        consumed: false,
    };
    let body_inner = render_story_blocks_with_sections(
        &body_paras,
        &ctx.fmt.styles,
        ctx.fmt,
        Some(&mut sec_hdr_ftr),
        ctx.warnings,
    )?;
    let (final_hdr, final_ftr) = if sec_hdr_ftr.consumed {
        (None, None)
    } else {
        (header_rid.as_deref(), footer_rid.as_deref())
    };
    let final_section = fmt.sections.last().map(|s| s.props).unwrap_or(fmt.section);

    let doc_xml = wrap_document_xml(&body_inner, &final_section, final_hdr, final_ftr);
    let styles_xml = build_styles_xml(fmt, ctx.warnings)?;
    let settings_xml = build_settings_xml(fmt.dop);
    let numbering_xml = build_numbering_xml(fmt, ctx.warnings)?;
    let core_xml = build_core_xml(input.meta, ctx.warnings)?;

    ctx.alloc_rel(REL_TYPE_STYLES, "styles.xml".to_owned(), false);
    ctx.alloc_rel(REL_TYPE_SETTINGS, "settings.xml".to_owned(), false);
    if numbering_xml.is_some() {
        ctx.alloc_rel(REL_TYPE_NUMBERING, "numbering.xml".to_owned(), false);
    }
    if footnotes_xml.is_some() {
        ctx.alloc_rel(REL_TYPE_FOOTNOTES, "footnotes.xml".to_owned(), false);
    }
    if endnotes_xml.is_some() {
        ctx.alloc_rel(REL_TYPE_ENDNOTES, "endnotes.xml".to_owned(), false);
    }
    if comments_xml.is_some() {
        ctx.alloc_rel(REL_TYPE_COMMENTS, "comments.xml".to_owned(), false);
    }

    let doc_rels_xml = build_doc_rels_xml(&ctx.doc_rels, ctx.warnings)?;
    let root_rels_xml = build_root_rels_xml(core_xml.is_some());
    let ct_xml = build_content_types_xml(
        &ctx.media_exts,
        ContentTypesFlags {
            has_num: numbering_xml.is_some(),
            has_ftn: footnotes_xml.is_some(),
            has_edn: endnotes_xml.is_some(),
            has_cmt: comments_xml.is_some(),
            has_hdr: header_xml.is_some(),
            has_ftr: footer_xml.is_some(),
            has_core: core_xml.is_some(),
        },
    );

    let mut entries: Vec<(String, Vec<u8>)> = vec![
        ("[Content_Types].xml".to_owned(), ct_xml.into_bytes()),
        ("_rels/.rels".to_owned(), root_rels_xml.into_bytes()),
        (
            "word/_rels/document.xml.rels".to_owned(),
            doc_rels_xml.into_bytes(),
        ),
        ("word/document.xml".to_owned(), doc_xml.into_bytes()),
        ("word/styles.xml".to_owned(), styles_xml.into_bytes()),
        ("word/settings.xml".to_owned(), settings_xml.into_bytes()),
    ];
    if let Some(num) = numbering_xml {
        entries.push(("word/numbering.xml".to_owned(), num.into_bytes()));
    }
    if let Some(ftn) = footnotes_xml {
        entries.push(("word/footnotes.xml".to_owned(), ftn.into_bytes()));
    }
    if let Some(edn) = endnotes_xml {
        entries.push(("word/endnotes.xml".to_owned(), edn.into_bytes()));
    }
    if let Some(cmt) = comments_xml {
        entries.push(("word/comments.xml".to_owned(), cmt.into_bytes()));
    }
    if let Some(hdr) = header_xml {
        entries.push(("word/header1.xml".to_owned(), hdr.into_bytes()));
    }
    if let Some(ftr) = footer_xml {
        entries.push(("word/footer1.xml".to_owned(), ftr.into_bytes()));
    }
    for (part_file, rels) in &ctx.part_rels {
        if !rels.is_empty() {
            let rels_xml = build_doc_rels_xml(rels, ctx.warnings)?;
            entries.push((format!("word/_rels/{part_file}.rels"), rels_xml.into_bytes()));
        }
    }
    if let Some(core) = core_xml {
        entries.push(("docProps/core.xml".to_owned(), core.into_bytes()));
    }
    for (part, bytes) in ctx.media_files {
        entries.push((part, bytes));
    }

    let borrowed: Vec<(String, &[u8])> = entries
        .iter()
        .map(|(k, v)| (k.clone(), v.as_slice()))
        .collect();
    let zip_bytes = write_zip_deterministic(&borrowed)?;
    let (pkg, store_warnings) = OoxmlPackage::from_bytes(&zip_bytes, input.limits)?;
    for w in store_warnings {
        ctx.warnings.push(w);
    }
    Ok(pkg)
}

fn extract_notes_xml(
    ctx: &mut DocBuilderCtx<'_>,
    fib: &WordFib,
    table: &[u8],
    is_endnote: bool,
) -> Result<Option<String>, IoError> {
    let (base_cp, len_cp, ref_lcb, txt_lcb) = if is_endnote {
        (
            fib.ccp_text
                .saturating_add(fib.ccp_ftn)
                .saturating_add(fib.ccp_hdd)
                .saturating_add(fib.ccp_atn),
            fib.ccp_edn,
            fib.plcfend_ref,
            fib.plcfend_txt,
        )
    } else {
        (fib.ccp_text, fib.ccp_ftn, fib.plcffnd_ref, fib.plcffnd_txt)
    };
    if len_cp == 0 {
        return Ok(None);
    }
    let Some(ref_slice) = fib.slice_table(table, ref_lcb) else {
        return Ok(None);
    };
    let Some(txt_slice) = fib.slice_table(table, txt_lcb) else {
        return Ok(None);
    };
    let Some((ref_cps, _)) = parse_plcf(ref_slice, 2) else {
        return Ok(None);
    };
    let Some(txt_cps) = parse_u32_array(txt_slice) else {
        return Ok(None);
    };
    let count = (ref_cps.len().saturating_sub(1)).min(txt_cps.len().saturating_sub(1));
    if count == 0 {
        return Ok(None);
    }
    let root_tag = if is_endnote { "endnotes" } else { "footnotes" };
    let item_tag = if is_endnote { "endnote" } else { "footnote" };
    let part_name = if is_endnote {
        "endnotes.xml"
    } else {
        "footnotes.xml"
    };
    let mut out = format!(r#"{XML_HEADER}<w:{root_tag} xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">"#);
    for i in 0..count {
        let ref_cp = ref_cps[i];
        let start_cp = base_cp.saturating_add(txt_cps[i]);
        let end_cp = base_cp.saturating_add(txt_cps[i + 1]);
        if end_cp <= start_cp {
            continue;
        }
        ctx.note_seq = ctx.note_seq.saturating_add(1);
        let id = ctx.note_seq;
        if is_endnote {
            ctx.endnote_cps.insert(ref_cp, id.to_string());
        } else {
            ctx.footnote_cps.insert(ref_cp, id.to_string());
        }
        let paras = collect_story_paragraphs_in_part(ctx, part_name, start_cp, end_cp, false)?;
        let inner = render_story_blocks(&paras, &ctx.fmt.styles, ctx.fmt, ctx.warnings)?;
        let _ = write!(out, r#"<w:{item_tag} w:id="{id}">{inner}</w:{item_tag}>"#);
    }
    let _ = write!(out, "</w:{root_tag}>");
    Ok(Some(out))
}

fn extract_comments_xml(
    ctx: &mut DocBuilderCtx<'_>,
    fib: &WordFib,
    table: &[u8],
) -> Result<Option<String>, IoError> {
    if fib.ccp_atn == 0 {
        return Ok(None);
    }
    let base_cp = fib
        .ccp_text
        .saturating_add(fib.ccp_ftn)
        .saturating_add(fib.ccp_hdd);
    let Some(ref_slice) = fib.slice_table(table, fib.plcfand_ref) else {
        return Ok(None);
    };
    let Some(txt_slice) = fib.slice_table(table, fib.plcfand_txt) else {
        return Ok(None);
    };
    let Some((ref_cps, _)) = parse_plcf(ref_slice, 30) else {
        return Ok(None);
    };
    let Some(txt_cps) = parse_u32_array(txt_slice) else {
        return Ok(None);
    };
    let count = (ref_cps.len().saturating_sub(1)).min(txt_cps.len().saturating_sub(1));
    if count == 0 {
        return Ok(None);
    }
    let mut out = format!(r#"{XML_HEADER}<w:comments xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">"#);
    for i in 0..count {
        let start_cp = base_cp.saturating_add(txt_cps[i]);
        let end_cp = base_cp.saturating_add(txt_cps[i + 1]);
        if end_cp <= start_cp {
            continue;
        }
        ctx.note_seq = ctx.note_seq.saturating_add(1);
        let id = ctx.note_seq;
        ctx.comment_cps.insert(ref_cps[i], id.to_string());
        let paras = collect_story_paragraphs_in_part(ctx, "comments.xml", start_cp, end_cp, false)?;
        let inner = render_story_blocks(&paras, &ctx.fmt.styles, ctx.fmt, ctx.warnings)?;
        let _ = write!(
            out,
            r#"<w:comment w:id="{id}" w:author="Word User">{inner}</w:comment>"#
        );
    }
    out.push_str("</w:comments>");
    Ok(Some(out))
}

fn extract_header_footer_xml(
    ctx: &mut DocBuilderCtx<'_>,
    fib: &WordFib,
    table: &[u8],
) -> Result<(Option<String>, Option<String>), IoError> {
    if fib.ccp_hdd == 0 {
        return Ok((None, None));
    }
    let Some(hdd_slice) = fib.slice_table(table, fib.plcfhdd) else {
        return Ok((None, None));
    };
    let Some(hdd_cps) = parse_u32_array(hdd_slice) else {
        return Ok((None, None));
    };
    let base = fib.ccp_text.saturating_add(fib.ccp_ftn);
    // In Plcfhdd for section 1: index 6 = odd header, index 8 = odd footer (plus even/first variants).
    let odd_hdr = read_hdd_story(ctx, base, &hdd_cps, 6, "hdr")?;
    let odd_ftr = read_hdd_story(ctx, base, &hdd_cps, 8, "ftr")?;
    Ok((odd_hdr, odd_ftr))
}

fn read_hdd_story(
    ctx: &mut DocBuilderCtx<'_>,
    base_cp: u32,
    hdd_cps: &[u32],
    idx: usize,
    tag: &str,
) -> Result<Option<String>, IoError> {
    let (Some(&s), Some(&e)) = (hdd_cps.get(idx), hdd_cps.get(idx + 1)) else {
        return Ok(None);
    };
    if e <= s {
        return Ok(None);
    }
    let part_name = if tag == "hdr" {
        "header1.xml"
    } else {
        "footer1.xml"
    };
    let paras =
        collect_story_paragraphs_in_part(ctx, part_name, base_cp + s, base_cp + e, false)?;
    let has_text = paras.iter().any(|p| !p.runs.is_empty());
    if !has_text {
        return Ok(None);
    }
    let inner = render_story_blocks(&paras, &ctx.fmt.styles, ctx.fmt, ctx.warnings)?;
    Ok(Some(format!(
        r#"{XML_HEADER}<w:{tag} xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}">{inner}</w:{tag}>"#
    )))
}

fn parse_u32_array(bytes: &[u8]) -> Option<Vec<u32>> {
    if bytes.len() < 4 || !bytes.len().is_multiple_of(4) {
        return None;
    }
    Some(
        bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect(),
    )
}

#[derive(Default)]
struct FieldState {
    in_instr: bool,
    instr: String,
    display_runs: Vec<(String, DocCharProps)>,
}

fn collect_story_paragraphs_in_part(
    ctx: &mut DocBuilderCtx<'_>,
    part_name: &'static str,
    start_cp: u32,
    end_cp: u32,
    allow_notes: bool,
) -> Result<Vec<DocParagraph>, IoError> {
    ctx.active_part = part_name;
    let res = collect_story_paragraphs(ctx, start_cp, end_cp, allow_notes);
    ctx.active_part = "document.xml";
    res
}

fn collect_story_paragraphs(
    ctx: &mut DocBuilderCtx<'_>,
    start_cp: u32,
    end_cp: u32,
    allow_notes: bool,
) -> Result<Vec<DocParagraph>, IoError> {
    let mut out = Vec::new();
    let max_cp = end_cp.min(u32::try_from(ctx.text.units.len()).unwrap_or(u32::MAX));
    let mut section_breaks = BTreeMap::new();
    if allow_notes && ctx.fmt.sections.len() > 1 {
        for sec in &ctx.fmt.sections[..ctx.fmt.sections.len() - 1] {
            if sec.end_cp > 0 && sec.end_cp <= max_cp {
                section_breaks.insert(sec.end_cp - 1, sec.props);
            }
        }
    }
    let mut para_start = start_cp;
    let mut cp = start_cp;
    while cp < max_cp {
        ctx.cancel.check()?;
        let u = ctx.text.units[cp as usize];
        if allow_notes
            && (u == 0x000C || u == 0x000D)
            && let Some(&sec_props) = section_breaks.get(&cp)
        {
            let mut para = build_one_paragraph(ctx, para_start, cp, false, allow_notes)?;
            para.para_props.in_table = false;
            para.sect_pr = Some(sec_props);
            out.push(para);
            para_start = cp + 1;
        } else if u == 0x000D || u == 0x0007 {
            let para = build_one_paragraph(ctx, para_start, cp, u == 0x0007, allow_notes)?;
            out.push(para);
            para_start = cp + 1;
        }
        cp += 1;
    }
    if para_start < max_cp {
        out.push(build_one_paragraph(
            ctx,
            para_start,
            max_cp,
            false,
            allow_notes,
        )?);
    }
    if out.is_empty() {
        out.push(DocParagraph {
            para_props: DocParaProps::default(),
            mark_chp: None,
            ends_cell: false,
            sect_pr: None,
            runs: Vec::new(),
        });
    }
    Ok(out)
}

fn build_one_paragraph(
    ctx: &mut DocBuilderCtx<'_>,
    start_cp: u32,
    end_cp: u32,
    is_cell_or_row_mark: bool,
    allow_notes: bool,
) -> Result<DocParagraph, IoError> {
    let mark_fc = ctx
        .text
        .fc_at_cp(end_cp)
        .or_else(|| ctx.text.fc_at_cp(start_cp));
    let mut para_props = mark_fc
        .and_then(|fc| ctx.fmt.papx_at_fc(fc))
        .cloned()
        .unwrap_or_default();
    let mark_chp = mark_fc.and_then(|fc| ctx.fmt.chpx_at_fc(fc)).cloned();
    if is_cell_or_row_mark && !para_props.in_table {
        para_props.in_table = true;
    }

    let mut items = Vec::new();
    let mut field_stack: Vec<FieldState> = Vec::new();
    let mut text_buf = String::new();
    let mut cur_chp: Option<DocCharProps> = None;

    for cp in start_cp..end_cp {
        let u = ctx.text.units[cp as usize];
        let chp = ctx
            .text
            .fc_at_cp(cp)
            .and_then(|fc| ctx.fmt.chpx_at_fc(fc))
            .cloned()
            .unwrap_or_default();

        match u {
            0x0013 => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                field_stack.push(FieldState {
                    in_instr: true,
                    instr: String::new(),
                    display_runs: Vec::new(),
                });
            }
            0x0014 => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                if let Some(top) = field_stack.last_mut() {
                    top.in_instr = false;
                }
            }
            0x0015 => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                if let Some(finished) = field_stack.pop() {
                    finalize_field(finished, &mut items, &mut field_stack, ctx);
                }
            }
            0x0001 if chp.is_special => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                if let Some(pic_off) = chp.pic_offset
                    && let Some(img) = extract_inline_image(
                        ctx.data_stream,
                        pic_off,
                        ctx.limits,
                        ctx.media_files.len(),
                        ctx.cancel,
                        ctx.warnings,
                    )?
                {
                    ctx.next_img_id = ctx.next_img_id.saturating_add(1);
                    let pic_id = ctx.next_img_id;
                    let file = format!("img_{pic_id}.{}", img.ext);
                    let part = format!("word/media/{file}");
                    let rel_id = ctx.alloc_story_rel(REL_TYPE_IMAGE, format!("media/{file}"), false);
                    ctx.media_exts.insert((img.ext, img.mime));
                    ctx.media_files.push((part, img.bytes));
                    items.push(DocInlineItem::Image {
                        rel_id,
                        width_emu: img.width_emu,
                        height_emu: img.height_emu,
                        pic_id,
                    });
                }
            }
            0x0002 if chp.is_special && allow_notes => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                if let Some(id) = ctx
                    .footnote_cps
                    .get(&cp)
                    .and_then(|s| s.parse::<u32>().ok())
                {
                    items.push(DocInlineItem::NoteRef {
                        is_endnote: false,
                        id,
                    });
                } else if let Some(id) =
                    ctx.endnote_cps.get(&cp).and_then(|s| s.parse::<u32>().ok())
                {
                    items.push(DocInlineItem::NoteRef {
                        is_endnote: true,
                        id,
                    });
                }
            }
            0x0005 if chp.is_special && allow_notes => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                if let Some(id) = ctx.comment_cps.get(&cp).and_then(|s| s.parse::<u32>().ok()) {
                    items.push(DocInlineItem::CommentRef { id });
                }
            }
            0x0009 => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                items.push(DocInlineItem::Tab { chp });
            }
            0x000B => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                items.push(DocInlineItem::Break(DocBreakKind::Line));
            }
            0x000C => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                items.push(DocInlineItem::Break(DocBreakKind::Page));
            }
            0x000E => {
                flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                items.push(DocInlineItem::Break(DocBreakKind::Column));
            }
            0x0000..=0x001F => {}
            other => {
                let decoded = decode_utf16_slice(&[other]);
                if let Some(top) = field_stack.last_mut()
                    && top.in_instr
                {
                    top.instr.push_str(&decoded);
                } else {
                    if cur_chp.as_ref() != Some(&chp) {
                        flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
                        cur_chp = Some(chp);
                    }
                    text_buf.push_str(&decoded);
                }
            }
        }
    }
    flush_text_buf(&mut text_buf, &mut cur_chp, &mut items, &mut field_stack);
    while let Some(dangling) = field_stack.pop() {
        finalize_field(dangling, &mut items, &mut field_stack, ctx);
    }

    Ok(DocParagraph {
        para_props,
        mark_chp,
        ends_cell: is_cell_or_row_mark,
        sect_pr: None,
        runs: items,
    })
}

fn flush_text_buf(
    buf: &mut String,
    cur_chp: &mut Option<DocCharProps>,
    items: &mut Vec<DocInlineItem>,
    field_stack: &mut [FieldState],
) {
    if buf.is_empty() {
        return;
    }
    let chp = cur_chp.take().unwrap_or_default();
    let text = std::mem::take(buf);
    if let Some(top) = field_stack.last_mut() {
        top.display_runs.push((text, chp));
    } else {
        items.push(DocInlineItem::Text { text, chp });
    }
}

fn finalize_field(
    field: FieldState,
    items: &mut Vec<DocInlineItem>,
    field_stack: &mut [FieldState],
    ctx: &mut DocBuilderCtx<'_>,
) {
    let trimmed = field.instr.trim();
    let upper = trimmed.to_ascii_uppercase();
    if upper.starts_with("DDE") || upper.starts_with("MACROBUTTON") {
        ctx.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("word/document.xml".to_owned()),
            message: "omitted active DDE/MACROBUTTON field in binary DOC".to_owned(),
        });
        return;
    }
    if upper.starts_with("HYPERLINK")
        && let Some(raw_url) = extract_hyperlink_arg(trimmed)
    {
        if let Some(clean_url) = sanitize_hyperlink_url(&raw_url) {
            let runs = if field.display_runs.is_empty() {
                vec![(clean_url.clone(), DocCharProps::default())]
            } else {
                field.display_runs
            };
            if let Some(parent) = field_stack.last_mut() {
                parent.display_runs.extend(runs);
            } else {
                let rel_id = ctx.alloc_story_rel(REL_TYPE_HYPERLINK, clean_url, true);
                items.push(DocInlineItem::Hyperlink { rel_id, runs });
            }
            return;
        }
        ctx.warnings.push(ImportWarning {
            kind: ImportWarningKind::Loss,
            part: Some("word/document.xml".to_owned()),
            message: format!("stripped unsafe hyperlink URL `{raw_url}` in binary DOC"),
        });
    }

    if let Some(parent) = field_stack.last_mut() {
        parent.display_runs.extend(field.display_runs);
    } else {
        for (text, chp) in field.display_runs {
            items.push(DocInlineItem::Text { text, chp });
        }
    }
}

fn extract_hyperlink_arg(instr: &str) -> Option<String> {
    let rest = instr.trim_start();
    let after = rest
        .strip_prefix("HYPERLINK")
        .or_else(|| rest.get(9..))?
        .trim_start();
    if let Some(quoted) = after.strip_prefix('"') {
        let end = quoted.find('"')?;
        return Some(quoted[..end].to_owned());
    }
    after.split_whitespace().next().map(str::to_owned)
}

fn render_story_blocks(
    paras: &[DocParagraph],
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
    fmt: &DocFormattingCatalog,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    render_story_blocks_with_sections(paras, styles, fmt, None, warnings)
}

const MAX_DOC_NESTED_TABLE_DEPTH: u32 = 8;

fn para_table_depth(p: &DocParagraph) -> u32 {
    if p.para_props.in_table {
        p.para_props.itap.max(1)
    } else {
        0
    }
}

#[derive(Clone, Copy)]
struct TableRenderCtx<'a> {
    style_ids: &'a BTreeMap<u16, String>,
    fmt: &'a DocFormattingCatalog,
    depth: u32,
}

fn render_story_blocks_with_sections(
    paras: &[DocParagraph],
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
    fmt: &DocFormattingCatalog,
    mut sec_hdr_ftr: Option<&mut SectionHdrFtr<'_>>,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    let style_ids = build_style_id_map(styles);
    let mut out = String::new();
    let mut i = 0usize;
    while i < paras.len() {
        if para_table_depth(&paras[i]) > 0 {
            let start = i;
            while i < paras.len() && para_table_depth(&paras[i]) > 0 {
                i += 1;
            }
            let para_refs: Vec<&DocParagraph> = paras[start..i].iter().collect();
            let ctx = TableRenderCtx {
                style_ids: &style_ids,
                fmt,
                depth: 1,
            };
            render_table_group_at_depth(&para_refs, &ctx, &mut out, warnings)?;
        } else {
            render_paragraph(
                &paras[i],
                &style_ids,
                fmt,
                sec_hdr_ftr.as_deref_mut(),
                &mut out,
                warnings,
            )?;
            i += 1;
        }
    }
    Ok(out)
}

struct DocTableRow<'a> {
    cells: Vec<Vec<&'a DocParagraph>>,
    edges: Vec<i32>,
    row_height_twips: Option<i16>,
    cant_split: bool,
    is_header: bool,
    autofit: bool,
    bidi_visual: bool,
    dxa_gap_half: Option<i16>,
    table_cell_margins: crate::doc::sprm::DocCellMargins,
    jc: Option<u8>,
    table_float: crate::doc::sprm::DocTableFloatProps,
    cell_props: Vec<crate::doc::sprm::DocTableCellProps>,
}

fn collect_table_rows_at_depth<'a>(
    paras: &[&'a DocParagraph],
    depth: u32,
) -> Vec<DocTableRow<'a>> {
    let mut rows = Vec::new();
    let mut cur_row: Vec<Vec<&'a DocParagraph>> = Vec::new();
    let mut cur_cell: Vec<&'a DocParagraph> = Vec::new();
    let mut last_edges: Vec<i32> = Vec::new();

    for &p in paras {
        if para_table_depth(p) > depth {
            cur_cell.push(p);
            continue;
        }
        let is_row_end = if depth <= 1 {
            p.para_props.is_ttp
        } else {
            p.para_props.is_inner_ttp
        };
        let is_cell_end = if depth <= 1 {
            p.ends_cell
        } else {
            p.para_props.is_inner_table_cell
        };
        if is_row_end {
            if !cur_cell.is_empty() {
                cur_row.push(std::mem::take(&mut cur_cell));
            }
            let row_edges = if !p.para_props.table_col_edges_twips.is_empty() {
                last_edges = p.para_props.table_col_edges_twips.clone();
                last_edges.clone()
            } else {
                last_edges.clone()
            };
            if !cur_row.is_empty() && rows.len() < MAX_DOC_TABLE_ROWS {
                rows.push(DocTableRow {
                    cells: std::mem::take(&mut cur_row),
                    edges: row_edges,
                    row_height_twips: p.para_props.table_row_height_twips,
                    cant_split: p.para_props.table_cant_split,
                    is_header: p.para_props.table_header,
                    autofit: p.para_props.table_autofit,
                    bidi_visual: p.para_props.table_bidi,
                    dxa_gap_half: p.para_props.table_dxa_gap_half,
                    table_cell_margins: p.para_props.table_cell_margins,
                    jc: p.para_props.table_jc,
                    table_float: p.para_props.table_float,
                    cell_props: p.para_props.table_cell_props.clone(),
                });
            }
        } else {
            cur_cell.push(p);
            if is_cell_end && cur_row.len() < MAX_DOC_TABLE_COLS {
                cur_row.push(std::mem::take(&mut cur_cell));
            }
        }
    }
    if !cur_cell.is_empty() {
        cur_row.push(cur_cell);
    }
    if !cur_row.is_empty() && rows.len() < MAX_DOC_TABLE_ROWS {
        rows.push(DocTableRow {
            cells: cur_row,
            edges: last_edges,
            row_height_twips: None,
            cant_split: false,
            is_header: false,
            autofit: false,
            bidi_visual: false,
            dxa_gap_half: None,
            table_cell_margins: crate::doc::sprm::DocCellMargins::default(),
            jc: None,
            table_float: crate::doc::sprm::DocTableFloatProps::default(),
            cell_props: Vec::new(),
        });
    }
    rows
}

fn build_unified_grid_edges(rows: &[DocTableRow<'_>]) -> Vec<i32> {
    let mut raw: Vec<i32> = Vec::new();
    for row in rows {
        if row.edges.len() >= 2 {
            raw.extend_from_slice(&row.edges);
        }
    }
    if raw.len() >= 2 {
        raw.sort_unstable();
        let mut merged: Vec<i32> = Vec::with_capacity(MAX_DOC_TABLE_COLS + 1);
        for e in raw {
            if merged.last().is_none_or(|&prev| e - prev > 20) {
                if merged.len() > MAX_DOC_TABLE_COLS {
                    if let Some(last) = merged.last_mut() {
                        *last = (*last).max(e);
                    }
                    break;
                }
                merged.push(e);
            }
        }
        if merged.len() >= 2 {
            return merged;
        }
    }
    let max_cols = rows
        .iter()
        .map(|r| r.cells.len())
        .max()
        .unwrap_or(1)
        .clamp(1, MAX_DOC_TABLE_COLS);
    (0..=max_cols as i32).map(|c| c * 2400).collect()
}

fn nearest_grid_edge_idx(grid_edges: &[i32], x: i32) -> usize {
    let mut best_idx = 0usize;
    let mut best_dist = i64::MAX;
    for (idx, &edge) in grid_edges.iter().enumerate() {
        let dist = (i64::from(edge) - i64::from(x)).abs();
        if dist < best_dist {
            best_dist = dist;
            best_idx = idx;
        }
    }
    best_idx
}

fn doc_table_jc_name(jc: Option<u8>) -> Option<&'static str> {
    match jc {
        Some(1) => Some("center"),
        Some(2) => Some("right"),
        _ => None,
    }
}

fn write_tr_pr_xml(row: &DocTableRow<'_>, grid_before: usize, out: &mut String) {
    let has_height = row.row_height_twips.is_some_and(|h| h != 0);
    let jc_val = doc_table_jc_name(row.jc);
    if grid_before == 0 && !row.cant_split && !has_height && !row.is_header && jc_val.is_none() {
        return;
    }
    out.push_str("<w:trPr>");
    if grid_before > 0 {
        let _ = write!(out, r#"<w:gridBefore w:val="{grid_before}"/>"#);
    }
    if row.cant_split {
        out.push_str("<w:cantSplit/>");
    }
    if let Some(h) = row.row_height_twips
        && h != 0
    {
        let abs_h = i32::from(h).unsigned_abs();
        let rule = if h < 0 { "exact" } else { "atLeast" };
        let _ = write!(out, r#"<w:trHeight w:val="{abs_h}" w:hRule="{rule}"/>"#);
    }
    if row.is_header {
        out.push_str("<w:tblHeader/>");
    }
    if let Some(jc) = jc_val {
        let _ = write!(out, r#"<w:jc w:val="{jc}"/>"#);
    }
    out.push_str("</w:trPr>");
}

fn emit_table_row(
    row: &DocTableRow<'_>,
    grid_edges: &[i32],
    ctx: &TableRenderCtx<'_>,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let grid_cols = grid_edges.len() - 1;
    let has_row_edges = row.edges.len() > row.cells.len() && !row.cells.is_empty();
    let grid_before = if has_row_edges {
        nearest_grid_edge_idx(grid_edges, row.edges[0]).min(grid_cols - 1)
    } else {
        0
    };
    out.push_str("<w:tr>");
    write_tr_pr_xml(row, grid_before, out);
    if has_row_edges {
        let mut grid_cursor = 0usize;
        for (c, cell_paras) in row.cells.iter().enumerate() {
            if grid_cursor >= grid_cols {
                break;
            }
            let x0 = row.edges[c];
            let x1 = row.edges[c + 1];
            let g0 = nearest_grid_edge_idx(grid_edges, x0).clamp(grid_cursor, grid_cols - 1);
            let g1 = nearest_grid_edge_idx(grid_edges, x1).clamp(g0 + 1, grid_cols);
            let span = (g1 - g0).max(1);
            let w = (x1 - x0).max(180);
            let cprops = row.cell_props.get(c).copied().unwrap_or_default();
            emit_table_cell(cell_paras, (w, span, cprops), ctx, out, warnings)?;
            grid_cursor = g1;
        }
    } else if row.cells.len() == 1 {
        let total_w = (grid_edges[grid_cols] - grid_edges[0]).max(180);
        let cprops = row.cell_props.first().copied().unwrap_or_default();
        emit_table_cell(
            &row.cells[0],
            (total_w, grid_cols, cprops),
            ctx,
            out,
            warnings,
        )?;
    } else {
        let mut col_idx = 0usize;
        for (c, cell_paras) in row.cells.iter().enumerate() {
            if col_idx >= grid_cols {
                break;
            }
            let span = if c + 1 == row.cells.len() {
                grid_cols - col_idx
            } else {
                1
            };
            let w = (grid_edges[col_idx + span] - grid_edges[col_idx]).max(180);
            let cprops = row.cell_props.get(c).copied().unwrap_or_default();
            emit_table_cell(cell_paras, (w, span, cprops), ctx, out, warnings)?;
            col_idx += span;
        }
    }
    out.push_str("</w:tr>");
    Ok(())
}

fn write_cell_margins_xml(
    tag: &str,
    margins: crate::doc::sprm::DocCellMargins,
    out: &mut String,
) {
    if margins.is_empty() {
        return;
    }
    let _ = write!(out, "<w:{tag}>");
    for (side, val) in [
        ("top", margins.top),
        ("left", margins.left),
        ("bottom", margins.bottom),
        ("right", margins.right),
    ] {
        if let Some(w) = val {
            let _ = write!(out, r#"<w:{side} w:w="{w}" w:type="dxa"/>"#);
        }
    }
    let _ = write!(out, "</w:{tag}>");
}

fn emit_table_cell(
    cell_paras: &[&DocParagraph],
    cell_layout: (i32, usize, crate::doc::sprm::DocTableCellProps),
    ctx: &TableRenderCtx<'_>,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let (width_twips, grid_span, cell_props) = cell_layout;
    let _ = write!(out, r#"<w:tc><w:tcPr><w:tcW w:w="{width_twips}" w:type="dxa"/>"#);
    if grid_span > 1 {
        let _ = write!(out, r#"<w:gridSpan w:val="{grid_span}"/>"#);
    }
    match cell_props.vmerge {
        Some(true) => out.push_str(r#"<w:vMerge w:val="restart"/>"#),
        Some(false) => out.push_str("<w:vMerge/>"),
        None => {}
    }
    write_cell_margins_xml("tcMar", cell_props.margins, out);
    match cell_props.valign {
        Some(1) => out.push_str(r#"<w:vAlign w:val="center"/>"#),
        Some(2) => out.push_str(r#"<w:vAlign w:val="bottom"/>"#),
        _ => {}
    }
    out.push_str("</w:tcPr>");
    let mut ends_with_para = false;
    let mut idx = 0usize;
    while idx < cell_paras.len() {
        if ctx.depth < MAX_DOC_NESTED_TABLE_DEPTH && para_table_depth(cell_paras[idx]) > ctx.depth {
            let start = idx;
            let mut nested_depth = para_table_depth(cell_paras[idx]);
            idx += 1;
            while idx < cell_paras.len() && para_table_depth(cell_paras[idx]) > ctx.depth {
                nested_depth = nested_depth.min(para_table_depth(cell_paras[idx]));
                idx += 1;
            }
            let nested_ctx = TableRenderCtx {
                style_ids: ctx.style_ids,
                fmt: ctx.fmt,
                depth: nested_depth.min(MAX_DOC_NESTED_TABLE_DEPTH),
            };
            let before_len = out.len();
            render_table_group_at_depth(&cell_paras[start..idx], &nested_ctx, out, warnings)?;
            if out.len() > before_len {
                ends_with_para = false;
            }
        } else {
            render_paragraph(cell_paras[idx], ctx.style_ids, ctx.fmt, None, out, warnings)?;
            ends_with_para = true;
            idx += 1;
        }
    }
    if !ends_with_para {
        out.push_str("<w:p/>");
    }
    out.push_str("</w:tc>");
    Ok(())
}

fn write_tblp_pr_xml(fp: crate::doc::sprm::DocTableFloatProps, out: &mut String) {
    if !fp.is_floating() {
        return;
    }
    out.push_str("<w:tblpPr");
    for (attr, val) in [
        ("leftFromText", fp.left_from_text),
        ("rightFromText", fp.right_from_text),
        ("topFromText", fp.top_from_text),
        ("bottomFromText", fp.bottom_from_text),
    ] {
        if let Some(v) = val
            && v >= 0
        {
            let _ = write!(out, r#" w:{attr}="{v}""#);
        }
    }
    let pc = fp.pc.unwrap_or(0);
    let vert_anchor = match (pc >> 4) & 3 {
        0 => "margin",
        1 => "page",
        _ => "text",
    };
    let horz_anchor = match (pc >> 6) & 3 {
        1 => "margin",
        2 => "page",
        _ => "text",
    };
    let _ = write!(
        out,
        r#" w:vertAnchor="{vert_anchor}" w:horzAnchor="{horz_anchor}""#
    );
    match fp.dxa_abs {
        Some(-4) => out.push_str(r#" w:tblpXSpec="center""#),
        Some(-8) => out.push_str(r#" w:tblpXSpec="right""#),
        Some(-12) => out.push_str(r#" w:tblpXSpec="inside""#),
        Some(-16) => out.push_str(r#" w:tblpXSpec="outside""#),
        Some(x) => {
            let _ = write!(out, r#" w:tblpX="{x}""#);
        }
        None => {}
    }
    match fp.dya_abs {
        Some(-4) => out.push_str(r#" w:tblpYSpec="top""#),
        Some(-8) => out.push_str(r#" w:tblpYSpec="center""#),
        Some(-12) => out.push_str(r#" w:tblpYSpec="bottom""#),
        Some(-16) => out.push_str(r#" w:tblpYSpec="inside""#),
        Some(-20) => out.push_str(r#" w:tblpYSpec="outside""#),
        Some(y) => {
            let _ = write!(out, r#" w:tblpY="{y}""#);
        }
        None => {}
    }
    out.push_str("/>");
}

#[cfg(test)]
fn render_table_group(
    paras: &[DocParagraph],
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
    fmt: &DocFormattingCatalog,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let style_ids = build_style_id_map(styles);
    let para_refs: Vec<&DocParagraph> = paras.iter().collect();
    let ctx = TableRenderCtx {
        style_ids: &style_ids,
        fmt,
        depth: 1,
    };
    render_table_group_at_depth(&para_refs, &ctx, out, warnings)
}

fn render_table_group_at_depth(
    paras: &[&DocParagraph],
    ctx: &TableRenderCtx<'_>,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let rows = collect_table_rows_at_depth(paras, ctx.depth);
    if rows.is_empty() {
        return Ok(());
    }
    let grid_edges = build_unified_grid_edges(&rows);
    let grid_cols = grid_edges.len() - 1;
    let left_edge = grid_edges[0];
    let total_w = (grid_edges[grid_cols] - left_edge).max(180);
    let tbl_jc = doc_table_jc_name(rows.first().and_then(|r| r.jc));
    let tbl_float = rows.first().map(|r| r.table_float).unwrap_or_default();
    let tbl_autofit = rows.first().is_some_and(|r| r.autofit);
    let tbl_bidi = rows.first().is_some_and(|r| r.bidi_visual);
    let resolved_cell_mar = rows
        .first()
        .map(|r| {
            let gap = r.dxa_gap_half.and_then(|g| u16::try_from(g).ok());
            crate::doc::sprm::DocCellMargins {
                top: r.table_cell_margins.top,
                left: r.table_cell_margins.left.or(gap),
                bottom: r.table_cell_margins.bottom,
                right: r.table_cell_margins.right.or(gap),
            }
        })
        .unwrap_or_default();
    out.push_str("<w:tbl><w:tblPr>");
    write_tblp_pr_xml(tbl_float, out);
    if tbl_bidi {
        out.push_str("<w:bidiVisual/>");
    }
    let _ = write!(out, r#"<w:tblW w:w="{total_w}" w:type="dxa"/>"#);
    if let Some(jc) = tbl_jc {
        let _ = write!(out, r#"<w:jc w:val="{jc}"/>"#);
    } else if left_edge != 0 {
        let _ = write!(out, r#"<w:tblInd w:w="{left_edge}" w:type="dxa"/>"#);
    }
    out.push_str("<w:tblBorders><w:top w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:left w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:bottom w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:right w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:insideH w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/><w:insideV w:val=\"single\" w:sz=\"4\" w:space=\"0\" w:color=\"auto\"/></w:tblBorders>");
    if !tbl_autofit {
        out.push_str(r#"<w:tblLayout w:type="fixed"/>"#);
    }
    write_cell_margins_xml("tblCellMar", resolved_cell_mar, out);
    out.push_str("</w:tblPr><w:tblGrid>");
    for pair in grid_edges.windows(2) {
        let w = (pair[1] - pair[0]).max(180);
        let _ = write!(out, r#"<w:gridCol w:w="{w}"/>"#);
    }
    out.push_str("</w:tblGrid>");
    for row in &rows {
        emit_table_row(row, &grid_edges, ctx, out, warnings)?;
    }
    out.push_str("</w:tbl>");
    Ok(())
}

fn render_paragraph(
    p: &DocParagraph,
    style_ids: &BTreeMap<u16, String>,
    fmt: &DocFormattingCatalog,
    sec_hdr_ftr: Option<&mut SectionHdrFtr<'_>>,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    out.push_str("<w:p>");
    let inherited_bidi = style_effective_bidi(p.para_props.istd, &fmt.styles);
    let mut mark_rpr = String::new();
    if let Some(chp) = &p.mark_chp {
        write_rpr_xml(chp, fmt, &mut mark_rpr);
    }
    write_ppr_xml_with_bidi(
        &p.para_props,
        style_ids,
        inherited_bidi,
        p.sect_pr.as_ref(),
        sec_hdr_ftr,
        &mark_rpr,
        out,
    );
    for item in &p.runs {
        match item {
            DocInlineItem::Text { text, chp } => {
                write_text_run(text, chp, fmt, out, warnings)?;
            }
            DocInlineItem::Break(kind) => match kind {
                DocBreakKind::Line => out.push_str("<w:r><w:br/></w:r>"),
                DocBreakKind::Page => out.push_str(r#"<w:r><w:br w:type="page"/></w:r>"#),
                DocBreakKind::Column => out.push_str(r#"<w:r><w:br w:type="column"/></w:r>"#),
            },
            DocInlineItem::Tab { chp } => {
                out.push_str("<w:r>");
                write_rpr_xml(chp, fmt, out);
                out.push_str("<w:tab/></w:r>");
            }
            DocInlineItem::Hyperlink { rel_id, runs } => {
                let _ = write!(out, r#"<w:hyperlink r:id="{rel_id}">"#);
                for (txt, chp) in runs {
                    write_text_run(txt, chp, fmt, out, warnings)?;
                }
                out.push_str("</w:hyperlink>");
            }
            DocInlineItem::Image {
                rel_id,
                width_emu,
                height_emu,
                pic_id,
            } => {
                write_drawing_run(rel_id, *width_emu, *height_emu, *pic_id, out);
            }
            DocInlineItem::NoteRef { is_endnote, id } => {
                let tag = if *is_endnote {
                    "endnoteReference"
                } else {
                    "footnoteReference"
                };
                let _ = write!(out, r#"<w:r><w:{tag} w:id="{id}"/></w:r>"#);
            }
            DocInlineItem::CommentRef { id } => {
                let _ = write!(out, r#"<w:r><w:commentReference w:id="{id}"/></w:r>"#);
            }
        }
    }
    out.push_str("</w:p>");
    Ok(())
}

fn doc_line_spacing_attrs(raw: Option<(i16, u16)>) -> Option<(u32, &'static str)> {
    let (dya, mult) = raw?;
    if mult != 0 {
        (dya > 0).then(|| (u32::from(dya as u16), "auto"))
    } else if dya > 0 {
        Some((u32::from(dya as u16), "atLeast"))
    } else if dya < 0 {
        Some((i32::from(dya).unsigned_abs(), "exact"))
    } else {
        None
    }
}

fn has_common_ppr_fields(pp: &DocParaProps, outline_fallback: Option<u8>) -> bool {
    pp.keep_next.is_some()
        || pp.keep_lines.is_some()
        || pp.page_break_before.is_some()
        || pp.frame.is_active()
        || pp.ilfo.is_some()
        || !pp.tab_stops.is_empty()
        || pp.bidi.is_some()
        || pp.space_before_twips.is_some()
        || pp.space_after_twips.is_some()
        || doc_line_spacing_attrs(pp.line_spacing_raw).is_some()
        || pp.left_indent_twips.is_some()
        || pp.right_indent_twips.is_some()
        || pp.first_indent_twips.is_some()
        || pp.jc.is_some()
        || pp.outline_lvl.or(outline_fallback).is_some_and(|l| l <= 8)
}

fn write_on_off_ppr_flag(out: &mut String, tag: &str, val: Option<bool>) {
    match val {
        Some(true) => {
            let _ = write!(out, "<w:{tag}/>");
        }
        Some(false) => {
            let _ = write!(out, r#"<w:{tag} w:val="0"/>"#);
        }
        None => {}
    }
}

fn write_frame_pr_xml(frame: crate::doc::sprm::DocFrameProps, out: &mut String) {
    if !frame.is_active() {
        return;
    }
    out.push_str("<w:framePr");
    if let Some(w) = frame.width_twips.filter(|&w| w > 0) {
        let _ = write!(out, r#" w:w="{w}""#);
    }
    if let Some(raw_h) = frame.height_abs_raw {
        let h = raw_h & 0x7FFF;
        if h > 0 {
            let rule = if (raw_h & 0x8000) != 0 {
                "atLeast"
            } else {
                "exact"
            };
            let _ = write!(out, r#" w:h="{h}" w:hRule="{rule}""#);
        } else {
            out.push_str(r#" w:hRule="auto""#);
        }
    }
    if let Some(hs) = frame.h_space_twips.filter(|&v| v >= 0) {
        let _ = write!(out, r#" w:hSpace="{hs}""#);
    }
    if let Some(vs) = frame.v_space_twips.filter(|&v| v >= 0) {
        let _ = write!(out, r#" w:vSpace="{vs}""#);
    }
    let wrap = match frame.wrap.unwrap_or(0) {
        1 => "notBeside",
        2 => "around",
        3 => "none",
        4 => "tight",
        5 => "through",
        _ => "auto",
    };
    let pc = frame.pc.unwrap_or(0x20);
    let v_anchor = match (pc >> 4) & 3 {
        0 => "margin",
        1 => "page",
        _ => "text",
    };
    let h_anchor = match (pc >> 6) & 3 {
        1 => "margin",
        2 => "page",
        _ => "text",
    };
    let _ = write!(
        out,
        r#" w:wrap="{wrap}" w:vAnchor="{v_anchor}" w:hAnchor="{h_anchor}""#
    );
    match frame.dxa_abs {
        Some(0) => out.push_str(r#" w:xAlign="left""#),
        Some(-4) => out.push_str(r#" w:xAlign="center""#),
        Some(-8) => out.push_str(r#" w:xAlign="right""#),
        Some(-12) => out.push_str(r#" w:xAlign="inside""#),
        Some(-16) => out.push_str(r#" w:xAlign="outside""#),
        Some(x) => {
            let _ = write!(out, r#" w:x="{x}""#);
        }
        None => {}
    }
    match frame.dya_abs {
        Some(-4) => out.push_str(r#" w:yAlign="top""#),
        Some(-8) => out.push_str(r#" w:yAlign="center""#),
        Some(-12) => out.push_str(r#" w:yAlign="bottom""#),
        Some(-16) => out.push_str(r#" w:yAlign="inside""#),
        Some(-20) => out.push_str(r#" w:yAlign="outside""#),
        Some(y) => {
            let _ = write!(out, r#" w:y="{y}""#);
        }
        None => {}
    }
    match frame.lock_anchor {
        Some(true) => out.push_str(r#" w:anchorLock="1""#),
        Some(false) => out.push_str(r#" w:anchorLock="0""#),
        None => {}
    }
    out.push_str("/>");
}

fn style_effective_bidi(
    istd: u16,
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
) -> bool {
    let mut cur = Some(istd);
    for _ in 0..32 {
        let Some(id) = cur else {
            break;
        };
        let Some(st) = styles.get(&id) else {
            break;
        };
        if let Some(b) = st.pap.bidi {
            return b;
        }
        cur = st.based_on;
    }
    false
}

fn write_common_ppr_fields(
    pp: &DocParaProps,
    inherited_bidi: bool,
    outline_fallback: Option<u8>,
    out: &mut String,
) {
    write_on_off_ppr_flag(out, "keepNext", pp.keep_next);
    write_on_off_ppr_flag(out, "keepLines", pp.keep_lines);
    write_on_off_ppr_flag(out, "pageBreakBefore", pp.page_break_before);
    write_frame_pr_xml(pp.frame, out);
    if let Some(ilfo) = pp.ilfo {
        let ilvl = if ilfo == 0 {
            0
        } else {
            pp.ilvl.unwrap_or(0).min(8)
        };
        let _ = write!(
            out,
            r#"<w:numPr><w:ilvl w:val="{ilvl}"/><w:numId w:val="{ilfo}"/></w:numPr>"#
        );
    }
    write_tabs_xml(&pp.tab_stops, out);
    write_on_off_ppr_flag(out, "bidi", pp.bidi);
    let line_attr = doc_line_spacing_attrs(pp.line_spacing_raw);
    if pp.space_before_twips.is_some() || pp.space_after_twips.is_some() || line_attr.is_some() {
        out.push_str("<w:spacing");
        if let Some(b) = pp.space_before_twips {
            let _ = write!(out, r#" w:before="{b}""#);
        }
        if let Some(a) = pp.space_after_twips {
            let _ = write!(out, r#" w:after="{a}""#);
        }
        if let Some((line, rule)) = line_attr {
            let _ = write!(out, r#" w:line="{line}" w:lineRule="{rule}""#);
        }
        out.push_str("/>");
    }
    write_ind_xml(pp, out);
    if let Some(raw_jc) = pp.jc {
        let effective_bidi = pp.bidi.unwrap_or(inherited_bidi);
        let logical_jc = if !pp.jc_is_logical && effective_bidi {
            match raw_jc {
                0 => 2,
                2 => 0,
                other => other,
            }
        } else {
            raw_jc
        };
        let val = match logical_jc {
            1 => "center",
            2 => "right",
            3 => "both",
            _ => "left",
        };
        let _ = write!(out, r#"<w:jc w:val="{val}"/>"#);
    }
    if let Some(lvl) = pp.outline_lvl.or(outline_fallback).filter(|&l| l <= 8) {
        let _ = write!(out, r#"<w:outlineLvl w:val="{lvl}"/>"#);
    }
}

#[cfg(test)]
fn write_ppr_xml(
    pp: &DocParaProps,
    style_ids: &BTreeMap<u16, String>,
    sect_pr: Option<&DocSectionProps>,
    sec_hdr_ftr: Option<&mut SectionHdrFtr<'_>>,
    out: &mut String,
) {
    write_ppr_xml_with_bidi(pp, style_ids, false, sect_pr, sec_hdr_ftr, "", out);
}

fn write_ppr_xml_with_bidi(
    pp: &DocParaProps,
    style_ids: &BTreeMap<u16, String>,
    inherited_bidi: bool,
    sect_pr: Option<&DocSectionProps>,
    sec_hdr_ftr: Option<&mut SectionHdrFtr<'_>>,
    mark_rpr_xml: &str,
    out: &mut String,
) {
    let style_id = style_ids.get(&pp.istd).map(String::as_str);
    let has_props = style_id.is_some()
        || has_common_ppr_fields(pp, None)
        || !mark_rpr_xml.is_empty()
        || sect_pr.is_some();
    if !has_props {
        return;
    }
    out.push_str("<w:pPr>");
    if let Some(sid) = style_id
        && let Ok(esc) = escape_xml_attr(sid)
    {
        let _ = write!(out, r#"<w:pStyle w:val="{esc}"/>"#);
    }
    write_common_ppr_fields(pp, inherited_bidi, None, out);
    out.push_str(mark_rpr_xml);
    if let Some(sec) = sect_pr {
        let (hdr, ftr) = match sec_hdr_ftr {
            Some(hf) if !hf.consumed => {
                hf.consumed = true;
                (hf.header_rid, hf.footer_rid)
            }
            _ => (None, None),
        };
        write_sect_pr_xml(sec, hdr, ftr, out);
    }
    out.push_str("</w:pPr>");
}

fn write_style_ppr_xml(
    st: &crate::doc::sprm::DocStyleEntry,
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
    out: &mut String,
) {
    let outline_fallback = (1..=9).contains(&st.sti).then(|| (st.sti - 1) as u8);
    if !has_common_ppr_fields(&st.pap, outline_fallback) {
        return;
    }
    let inherited_bidi = st
        .based_on
        .is_some_and(|b| style_effective_bidi(b, styles));
    out.push_str("<w:pPr>");
    write_common_ppr_fields(&st.pap, inherited_bidi, outline_fallback, out);
    out.push_str("</w:pPr>");
}

fn write_text_run(
    text: &str,
    chp: &DocCharProps,
    fmt: &DocFormattingCatalog,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let cleaned = sanitize_xml_chars(text, warnings);
    if cleaned.is_empty() {
        return Ok(());
    }
    out.push_str("<w:r>");
    write_rpr_xml(chp, fmt, out);
    let esc = escape_xml(&cleaned)?;
    let _ = write!(out, r#"<w:t xml:space="preserve">{esc}</w:t></w:r>"#);
    Ok(())
}

fn write_rfonts_xml(
    ascii: Option<&str>,
    h_ansi: Option<&str>,
    east_asia: Option<&str>,
    cs: Option<&str>,
    out: &mut String,
) {
    fn non_empty_trimmed(opt: Option<&str>) -> Option<&str> {
        opt.map(str::trim).filter(|s| !s.is_empty())
    }
    let ascii = non_empty_trimmed(ascii);
    let h_ansi = non_empty_trimmed(h_ansi);
    let east_asia = non_empty_trimmed(east_asia);
    let cs = non_empty_trimmed(cs);
    if ascii.is_none() && h_ansi.is_none() && east_asia.is_none() && cs.is_none() {
        return;
    }
    out.push_str("<w:rFonts");
    for (attr, val) in [
        ("ascii", ascii),
        ("hAnsi", h_ansi),
        ("eastAsia", east_asia),
        ("cs", cs),
    ] {
        if let Some(name) = val
            && let Ok(esc) = escape_xml_attr(name)
        {
            let _ = write!(out, r#" w:{attr}="{esc}""#);
        }
    }
    out.push_str("/>");
}

fn build_settings_xml(dop: DocDocumentProps) -> String {
    let has_compat = dop.no_tab_hang_ind
        || dop.space_for_ul
        || dop.balance_sbcs_dbcs
        || dop.do_not_leave_backslash_alone
        || dop.ul_trail_space
        || dop.do_not_expand_shift_return;
    if !dop.mirror_margins && dop.default_tab_stop_twips.is_none() && !has_compat {
        return format!(r#"{XML_HEADER}<w:settings xmlns:w="{WML_NS}"/>"#);
    }
    let mut out = format!(r#"{XML_HEADER}<w:settings xmlns:w="{WML_NS}">"#);
    if dop.mirror_margins {
        out.push_str("<w:mirrorMargins/>");
    }
    if let Some(tab) = dop.default_tab_stop_twips {
        let _ = write!(out, r#"<w:defaultTabStop w:val="{tab}"/>"#);
    }
    if has_compat {
        out.push_str("<w:compat>");
        // Strict ECMA-376 CT_Compat child element order:
        if dop.space_for_ul {
            out.push_str("<w:spaceForUL/>");
        }
        if dop.balance_sbcs_dbcs {
            out.push_str("<w:balanceSingleByteDoubleByteWidth/>");
        }
        if dop.do_not_leave_backslash_alone {
            out.push_str("<w:doNotLeaveBackslashAlone/>");
        }
        if dop.ul_trail_space {
            out.push_str("<w:ulTrailSpace/>");
        }
        if dop.do_not_expand_shift_return {
            out.push_str("<w:doNotExpandShiftReturn/>");
        }
        if dop.no_tab_hang_ind {
            out.push_str("<w:noTabHangInd/>");
        }
        out.push_str("</w:compat>");
    }
    out.push_str("</w:settings>");
    out
}

fn write_rpr_xml(chp: &DocCharProps, fmt: &DocFormattingCatalog, out: &mut String) {
    let ascii = chp.ftc_ascii.and_then(|ftc| fmt.font_name(ftc));
    let h_ansi = chp.ftc_h_ansi.and_then(|ftc| fmt.font_name(ftc)).or(ascii);
    let east_asia = chp.ftc_east_asia.and_then(|ftc| fmt.font_name(ftc));
    let cs = chp.ftc_cs.and_then(|ftc| fmt.font_name(ftc));
    let has_props = ascii.is_some()
        || h_ansi.is_some()
        || east_asia.is_some()
        || cs.is_some()
        || chp.bold.is_some()
        || chp.bold_cs.is_some()
        || chp.italic.is_some()
        || chp.italic_cs.is_some()
        || chp.strike.is_some()
        || chp.dstrike.is_some()
        || chp.underline.is_some()
        || chp.size_hp.is_some()
        || chp.size_cs_hp.is_some()
        || chp.vert_align.is_some()
        || chp.color_hex.is_some()
        || chp.highlight.is_some()
        || chp.small_caps.is_some()
        || chp.all_caps.is_some()
        || chp.vanish.is_some()
        || chp.rtl.is_some();
    if !has_props {
        return;
    }
    let start_len = out.len();
    out.push_str("<w:rPr>");
    let inner_start = out.len();
    write_rfonts_xml(ascii, h_ansi, east_asia, cs, out);
    write_bool_rpr(out, "w:b", chp.bold);
    write_bool_rpr(out, "w:bCs", chp.bold_cs);
    write_bool_rpr(out, "w:i", chp.italic);
    write_bool_rpr(out, "w:iCs", chp.italic_cs);
    write_bool_rpr(out, "w:caps", chp.all_caps);
    write_bool_rpr(out, "w:smallCaps", chp.small_caps);
    write_bool_rpr(out, "w:strike", chp.strike);
    write_bool_rpr(out, "w:dstrike", chp.dstrike);
    write_bool_rpr(out, "w:vanish", chp.vanish);
    if let Some(hex) = &chp.color_hex {
        let _ = write!(out, r#"<w:color w:val="{hex}"/>"#);
    }
    if let Some(sz) = chp.size_hp.filter(|&s| s > 0) {
        let _ = write!(out, r#"<w:sz w:val="{sz}"/>"#);
    }
    if let Some(sz_cs) = chp.size_cs_hp.or(chp.size_hp).filter(|&s| s > 0) {
        let _ = write!(out, r#"<w:szCs w:val="{sz_cs}"/>"#);
    }
    if let Some(hl) = chp.highlight {
        let _ = write!(out, r#"<w:highlight w:val="{hl}"/>"#);
    }
    if let Some(kul) = chp.underline {
        let val = match kul {
            0 => "none",
            3 => "double",
            4 => "dotted",
            6 => "thick",
            7 => "dash",
            11 => "wave",
            _ => "single",
        };
        let _ = write!(out, r#"<w:u w:val="{val}"/>"#);
    }
    if let Some(iss) = chp.vert_align {
        match iss {
            1 => out.push_str(r#"<w:vertAlign w:val="superscript"/>"#),
            2 => out.push_str(r#"<w:vertAlign w:val="subscript"/>"#),
            _ => {}
        }
    }
    write_bool_rpr(out, "w:rtl", chp.rtl);
    if out.len() == inner_start {
        out.truncate(start_len);
        return;
    }
    out.push_str("</w:rPr>");
}

fn write_bool_rpr(out: &mut String, tag: &str, val: Option<bool>) {
    match val {
        Some(true) => {
            let _ = write!(out, "<{tag}/>");
        }
        Some(false) => {
            let _ = write!(out, r#"<{tag} w:val="0"/>"#);
        }
        None => {}
    }
}

fn write_drawing_run(rel_id: &str, cx: i64, cy: i64, pic_id: u32, out: &mut String) {
    let _ = write!(
        out,
        r#"<w:r><w:drawing><wp:inline xmlns:wp="{WP_NS}" distT="0" distB="0" distL="0" distR="0"><wp:extent cx="{cx}" cy="{cy}"/><wp:docPr id="{pic_id}" name="Picture {pic_id}"/><a:graphic xmlns:a="{DRAWINGML_NS}"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/picture"><pic:pic xmlns:pic="{PIC_NS}"><pic:nvPicPr><pic:cNvPr id="{pic_id}" name="Picture {pic_id}"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed="{rel_id}" xmlns:r="{RELS_NS}"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="{cx}" cy="{cy}"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic></wp:inline></w:drawing></w:r>"#
    );
}

fn sanitize_xml_chars(input: &str, warnings: &mut WarningCollector) -> String {
    if is_valid_xml_text(input) {
        return input.to_owned();
    }
    warnings.push(ImportWarning {
        kind: ImportWarningKind::Repair,
        part: Some("word/document.xml".to_owned()),
        message: "stripped invalid XML control characters from binary DOC text".to_owned(),
    });
    input
        .chars()
        .filter(|&c| matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}'))
        .collect()
}

fn ooxml_style_id_for(st: &crate::doc::sprm::DocStyleEntry) -> String {
    if (1..=9).contains(&st.sti) {
        return format!("Heading{}", st.sti);
    }
    if st.sti == 0 {
        return "Normal".to_owned();
    }
    let cleaned: String = st
        .name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect();
    if cleaned.is_empty() {
        format!("DocStyle{}", st.istd)
    } else {
        cleaned
    }
}

fn write_sect_pr_xml(
    sec: &DocSectionProps,
    header_rid: Option<&str>,
    footer_rid: Option<&str>,
    out: &mut String,
) {
    out.push_str("<w:sectPr>");
    if let Some(rid) = header_rid {
        let _ = write!(
            out,
            r#"<w:headerReference w:type="default" r:id="{rid}"/>"#
        );
    }
    if let Some(rid) = footer_rid {
        let _ = write!(
            out,
            r#"<w:footerReference w:type="default" r:id="{rid}"/>"#
        );
    }
    let sec_type = match sec.bkc {
        0 => Some("continuous"),
        1 => Some("nextColumn"),
        3 => Some("evenPage"),
        4 => Some("oddPage"),
        _ => None,
    };
    if let Some(t) = sec_type {
        let _ = write!(out, r#"<w:type w:val="{t}"/>"#);
    }
    let orient = if sec.landscape && sec.width_twips > sec.height_twips {
        r#" w:orient="landscape""#
    } else {
        ""
    };
    let _ = write!(
        out,
        r#"<w:pgSz w:w="{}" w:h="{}"{orient}/><w:pgMar w:top="{}" w:right="{}" w:bottom="{}" w:left="{}" w:header="{}" w:footer="{}" w:gutter="0"/>"#,
        sec.width_twips,
        sec.height_twips,
        sec.mar_top,
        sec.mar_right,
        sec.mar_bottom,
        sec.mar_left,
        sec.mar_header,
        sec.mar_footer
    );
    if sec.col_count > 1 || sec.col_sep {
        let sep = if sec.col_sep { r#" w:sep="1""# } else { "" };
        let _ = write!(
            out,
            r#"<w:cols w:num="{}" w:space="{}"{sep}/>"#,
            sec.col_count.max(1),
            sec.col_space
        );
    }
    if sec.bidi {
        out.push_str("<w:bidi/>");
    }
    out.push_str("</w:sectPr>");
}

fn wrap_document_xml(
    body_inner: &str,
    sec: &DocSectionProps,
    header_rid: Option<&str>,
    footer_rid: Option<&str>,
) -> String {
    let mut sect_pr = String::new();
    write_sect_pr_xml(sec, header_rid, footer_rid, &mut sect_pr);
    format!(
        r#"{XML_HEADER}<w:document xmlns:w="{WML_NS}" xmlns:r="{RELS_NS}"><w:body>{body_inner}{sect_pr}</w:body></w:document>"#
    )
}

fn istd_has_cycle(
    start: u16,
    base_istd: u16,
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
) -> bool {
    let mut cur = Some(base_istd);
    for _ in 0..=styles.len().min(64) {
        let Some(id) = cur else {
            return false;
        };
        if id == start {
            return true;
        }
        cur = styles.get(&id).and_then(|s| s.based_on);
    }
    true
}

fn build_style_id_map(
    styles: &BTreeMap<u16, crate::doc::sprm::DocStyleEntry>,
) -> BTreeMap<u16, String> {
    let mut id_by_istd: BTreeMap<u16, String> = BTreeMap::new();
    let mut seen_lower = BTreeSet::new();
    seen_lower.insert("normal".to_owned());
    if styles.contains_key(&0) {
        id_by_istd.insert(0, "Normal".to_owned());
    }
    for st in styles.values() {
        if !st.is_para || st.istd == 0 {
            continue;
        }
        let base = ooxml_style_id_for(st);
        let sid = if seen_lower.insert(base.to_ascii_lowercase()) {
            base
        } else {
            let mut candidate = format!("DocStyle{}", st.istd);
            if !seen_lower.insert(candidate.to_ascii_lowercase()) {
                let mut suffix = 1usize;
                loop {
                    candidate = format!("DocStyle{}_{suffix}", st.istd);
                    if seen_lower.insert(candidate.to_ascii_lowercase()) {
                        break;
                    }
                    suffix += 1;
                }
            }
            candidate
        };
        id_by_istd.insert(st.istd, sid);
    }
    id_by_istd
}

fn build_styles_xml(
    fmt: &DocFormattingCatalog,
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    let mut out = format!(r#"{XML_HEADER}<w:styles xmlns:w="{WML_NS}">"#);
    let d_ascii = fmt
        .default_fonts
        .ftc_ascii
        .and_then(|ftc| fmt.font_name(ftc));
    let d_h_ansi = fmt
        .default_fonts
        .ftc_h_ansi
        .and_then(|ftc| fmt.font_name(ftc))
        .or(d_ascii);
    let d_east_asia = fmt
        .default_fonts
        .ftc_east_asia
        .and_then(|ftc| fmt.font_name(ftc));
    let d_cs = fmt.default_fonts.ftc_cs.and_then(|ftc| fmt.font_name(ftc));
    if d_ascii.is_some() || d_h_ansi.is_some() || d_east_asia.is_some() || d_cs.is_some() {
        out.push_str("<w:docDefaults><w:rPrDefault><w:rPr>");
        write_rfonts_xml(d_ascii, d_h_ansi, d_east_asia, d_cs, &mut out);
        out.push_str("</w:rPr></w:rPrDefault></w:docDefaults>");
    }
    let mut id_by_istd = build_style_id_map(&fmt.styles);
    id_by_istd.entry(0).or_insert_with(|| "Normal".to_owned());

    out.push_str(r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/>"#);
    if let Some(normal) = fmt.styles.get(&0) {
        write_style_ppr_xml(normal, &fmt.styles, &mut out);
        write_rpr_xml(&normal.chp, fmt, &mut out);
    }
    out.push_str("</w:style>");

    for (&istd, sid) in &id_by_istd {
        if istd == 0 {
            continue;
        }
        let Some(st) = fmt.styles.get(&istd) else {
            continue;
        };
        let esc_id = escape_xml_attr(sid)?;
        let disp = if st.name.is_empty() {
            sid.clone()
        } else {
            st.name.clone()
        };
        let clean_disp = sanitize_xml_chars(&disp, warnings);
        let (raw_primary, raw_aliases) = match clean_disp.split_once(',') {
            Some((p, a)) => (p.trim(), Some(a.trim())),
            None => (clean_disp.as_str(), None),
        };
        let primary = if raw_primary.is_empty() {
            sid.as_str()
        } else {
            raw_primary
        };
        let esc_name = escape_xml_attr(primary)?;
        let _ = write!(
            out,
            r#"<w:style w:type="paragraph" w:styleId="{esc_id}"><w:name w:val="{esc_name}"/>"#
        );
        if let Some(aliases) = raw_aliases.filter(|a| !a.is_empty()) {
            let esc_aliases = escape_xml_attr(aliases)?;
            let _ = write!(out, r#"<w:aliases w:val="{esc_aliases}"/>"#);
        }
        if let Some(base_istd) = st.based_on
            && !istd_has_cycle(istd, base_istd, &fmt.styles)
            && let Some(base_sid) = id_by_istd.get(&base_istd)
        {
            let esc_base = escape_xml_attr(base_sid)?;
            let _ = write!(out, r#"<w:basedOn w:val="{esc_base}"/>"#);
        }
        write_style_ppr_xml(st, &fmt.styles, &mut out);
        write_rpr_xml(&st.chp, fmt, &mut out);
        out.push_str("</w:style>");
    }
    out.push_str("</w:styles>");
    Ok(out)
}

fn build_numbering_xml(
    fmt: &DocFormattingCatalog,
    warnings: &mut WarningCollector,
) -> Result<Option<String>, IoError> {
    if fmt.lists.lists.is_empty() || fmt.lists.lfo_to_lsid.is_empty() {
        return Ok(None);
    }
    let mut out = format!(r#"{XML_HEADER}<w:numbering xmlns:w="{WML_NS}">"#);
    let mut lsid_to_abs = BTreeMap::new();
    for (idx, (&lsid, levels)) in fmt.lists.lists.iter().enumerate() {
        let abs_id = idx + 1;
        lsid_to_abs.insert(lsid, abs_id);
        let _ = write!(out, r#"<w:abstractNum w:abstractNumId="{abs_id}">"#);
        for (ilvl, lvl) in levels.iter().enumerate() {
            write_num_level(ilvl, lvl, &mut out, warnings)?;
        }
        out.push_str("</w:abstractNum>");
    }
    for (idx, lsid) in fmt.lists.lfo_to_lsid.iter().enumerate() {
        if let Some(&abs_id) = lsid_to_abs.get(lsid) {
            let num_id = idx + 1;
            let _ = write!(
                out,
                r#"<w:num w:numId="{num_id}"><w:abstractNumId w:val="{abs_id}"/></w:num>"#
            );
        }
    }
    out.push_str("</w:numbering>");
    Ok(Some(out))
}

fn write_tabs_xml(stops: &[crate::doc::sprm::DocTabStop], out: &mut String) {
    if stops.is_empty() {
        return;
    }
    out.push_str("<w:tabs>");
    for stop in stops {
        let val = match stop.jc {
            1 => "center",
            2 => "right",
            3 => "decimal",
            4 => "bar",
            5 => "clear",
            6 => "num",
            _ => "left",
        };
        let leader = if stop.jc == 5 {
            None
        } else {
            match stop.leader {
                1 => Some("dot"),
                2 => Some("hyphen"),
                3 | 4 => Some("underscore"),
                5 => Some("middleDot"),
                _ => None,
            }
        };
        let _ = write!(out, r#"<w:tab w:val="{val}" w:pos="{}""#, stop.pos_twips);
        if let Some(l) = leader {
            let _ = write!(out, r#" w:leader="{l}""#);
        }
        out.push_str("/>");
    }
    out.push_str("</w:tabs>");
}

fn write_ind_xml(pp: &DocParaProps, out: &mut String) {
    if pp.left_indent_twips.is_none()
        && pp.right_indent_twips.is_none()
        && pp.first_indent_twips.is_none()
    {
        return;
    }
    out.push_str("<w:ind");
    if let Some(l) = pp.left_indent_twips {
        let _ = write!(out, r#" w:left="{l}""#);
    }
    if let Some(r) = pp.right_indent_twips {
        let _ = write!(out, r#" w:right="{r}""#);
    }
    if let Some(f) = pp.first_indent_twips {
        if f >= 0 {
            let _ = write!(out, r#" w:firstLine="{f}""#);
        } else {
            let _ = write!(out, r#" w:hanging="{}""#, -f);
        }
    }
    out.push_str("/>");
}

fn format_num_level_text(ilvl: usize, nfc: u8, raw: &str) -> String {
    if nfc == 23 {
        let mut out = String::with_capacity(raw.len().max(3));
        for ch in raw.chars() {
            let mapped = match ch {
                '\u{F0B7}' | '\u{00B7}' => '\u{2022}',
                '\u{F0A7}' => '\u{25AA}',
                '\u{F0A8}' => '\u{25C6}',
                '\u{F0D8}' => '\u{27A2}',
                '\u{F0FC}' => '\u{2713}',
                '\u{F000}'..='\u{F0FF}' => '\u{2022}',
                _ => ch,
            };
            out.push(mapped);
        }
        return if out.is_empty() {
            "\u{2022}".to_owned()
        } else {
            out
        };
    }
    if raw.is_empty() {
        return format!("%{}.", ilvl + 1);
    }
    let mut out = String::with_capacity(raw.len() + 2);
    for c in raw.chars() {
        let u = c as u32;
        if u < 9 {
            out.push('%');
            out.push(char::from_u32('1' as u32 + u).unwrap_or('1'));
        } else {
            out.push(c);
        }
    }
    out
}

fn write_num_level(
    ilvl: usize,
    lvl: &DocListLevel,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let num_fmt = match lvl.nfc {
        0 => "decimal",
        1 => "upperRoman",
        2 => "lowerRoman",
        3 => "upperLetter",
        4 => "lowerLetter",
        5 => "ordinal",
        22 => "decimalZero",
        23 => "bullet",
        255 => "none",
        _ => "decimal",
    };
    let lvl_jc = match lvl.jc {
        1 => "center",
        2 => "right",
        _ => "left",
    };
    let suff_xml = match lvl.ixch_follow {
        1 => r#"<w:suff w:val="space"/>"#,
        2 => r#"<w:suff w:val="nothing"/>"#,
        _ => "",
    };
    let txt = format_num_level_text(ilvl, lvl.nfc, &lvl.text);
    let clean_txt = sanitize_xml_chars(&txt, warnings);
    let esc_txt = escape_xml_attr(&clean_txt)?;
    let _ = write!(
        out,
        r#"<w:lvl w:ilvl="{ilvl}"><w:start w:val="{}"/><w:numFmt w:val="{num_fmt}"/>{suff_xml}<w:lvlText w:val="{esc_txt}"/><w:lvlJc w:val="{lvl_jc}"/>"#,
        lvl.start_at.max(0),
    );
    let has_ppr = !lvl.pap.tab_stops.is_empty()
        || lvl.pap.left_indent_twips.is_some()
        || lvl.pap.right_indent_twips.is_some()
        || lvl.pap.first_indent_twips.is_some();
    if has_ppr {
        out.push_str("<w:pPr>");
        write_tabs_xml(&lvl.pap.tab_stops, out);
        write_ind_xml(&lvl.pap, out);
        out.push_str("</w:pPr>");
    }
    out.push_str("</w:lvl>");
    Ok(())
}

fn build_core_xml(
    meta: &DocCoreMetadata,
    warnings: &mut WarningCollector,
) -> Result<Option<String>, IoError> {
    if meta.title.is_none()
        && meta.subject.is_none()
        && meta.author.is_none()
        && meta.keywords.is_none()
        && meta.comments.is_none()
    {
        return Ok(None);
    }
    let mut out = format!(
        r#"{XML_HEADER}<cp:coreProperties xmlns:cp="{CP_NS}" xmlns:dc="{DC_NS}" xmlns:xsi="{XSI_NS}">"#
    );
    write_core_field(&mut out, "dc:title", meta.title.as_deref(), warnings)?;
    write_core_field(&mut out, "dc:subject", meta.subject.as_deref(), warnings)?;
    write_core_field(&mut out, "dc:creator", meta.author.as_deref(), warnings)?;
    write_core_field(&mut out, "cp:keywords", meta.keywords.as_deref(), warnings)?;
    write_core_field(
        &mut out,
        "dc:description",
        meta.comments.as_deref(),
        warnings,
    )?;
    out.push_str("</cp:coreProperties>");
    Ok(Some(out))
}

fn write_core_field(
    out: &mut String,
    tag: &str,
    val: Option<&str>,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    if let Some(v) = val {
        let clean = sanitize_xml_chars(v, warnings);
        let esc = escape_xml(&clean)?;
        let _ = write!(out, "<{tag}>{esc}</{tag}>");
    }
    Ok(())
}

fn build_doc_rels_xml(
    rels: &[(String, String, String, bool)],
    warnings: &mut WarningCollector,
) -> Result<String, IoError> {
    let mut out = format!(r#"{XML_HEADER}<Relationships xmlns="{OPC_RELS_NS}">"#);
    for (id, ty, target, external) in rels {
        let clean_target = sanitize_xml_chars(target, warnings);
        let esc_t = escape_xml_attr(&clean_target)?;
        let mode = if *external {
            r#" TargetMode="External""#
        } else {
            ""
        };
        let _ = write!(
            out,
            r#"<Relationship Id="{id}" Type="{ty}" Target="{esc_t}"{mode}/>"#
        );
    }
    out.push_str("</Relationships>");
    Ok(out)
}

fn build_root_rels_xml(has_core: bool) -> String {
    let mut out = format!(
        r#"{XML_HEADER}<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/>"#
    );
    if has_core {
        let _ = write!(
            out,
            r#"<Relationship Id="rId2" Type="{REL_TYPE_CORE_PROPERTIES}" Target="docProps/core.xml"/>"#
        );
    }
    out.push_str("</Relationships>");
    out
}

fn build_content_types_xml(
    media_exts: &BTreeSet<(&'static str, &'static str)>,
    flags: ContentTypesFlags,
) -> String {
    let mut out = format!(
        r#"{XML_HEADER}<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="{CONTENT_TYPE_XML}"/>"#
    );
    for (ext, mime) in media_exts {
        let _ = write!(out, r#"<Default Extension="{ext}" ContentType="{mime}"/>"#);
    }
    let _ = write!(
        out,
        r#"<Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
    );
    if flags.has_num {
        let _ = write!(
            out,
            r#"<Override PartName="/word/numbering.xml" ContentType="{CONTENT_TYPE_NUMBERING}"/>"#
        );
    }
    if flags.has_ftn {
        let _ = write!(
            out,
            r#"<Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/>"#
        );
    }
    if flags.has_edn {
        let _ = write!(
            out,
            r#"<Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/>"#
        );
    }
    if flags.has_cmt {
        let _ = write!(
            out,
            r#"<Override PartName="/word/comments.xml" ContentType="{CONTENT_TYPE_COMMENTS}"/>"#
        );
    }
    if flags.has_hdr {
        let _ = write!(
            out,
            r#"<Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>"#
        );
    }
    if flags.has_ftr {
        let _ = write!(
            out,
            r#"<Override PartName="/word/footer1.xml" ContentType="{CONTENT_TYPE_FOOTER}"/>"#
        );
    }
    if flags.has_core {
        let _ = write!(
            out,
            r#"<Override PartName="/docProps/core.xml" ContentType="{CONTENT_TYPE_CORE_PROPERTIES}"/>"#
        );
    }
    out.push_str("</Types>");
    out
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{PartId, ResourceLimits};
    use rocx_store::REL_TYPE_HYPERLINK;

    use super::*;
    use crate::doc::fib::FcLcb;

    fn encode_utf16_units(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    fn append_plcf_u32(table: &mut Vec<u8>, cps: &[u32], elem_bytes: usize) -> FcLcb {
        let fc = table.len() as u32;
        for &cp in cps {
            table.extend_from_slice(&cp.to_le_bytes());
        }
        let n_elems = cps.len().saturating_sub(1);
        table.extend(std::iter::repeat_n(0u8, n_elems * elem_bytes));
        FcLcb {
            fc,
            lcb: table.len() as u32 - fc,
        }
    }

    fn push_hyperlink_story(units: &mut Vec<u16>, url: &str, label: &str) -> u32 {
        let start = units.len() as u32;
        units.push(0x0013);
        units.extend(encode_utf16_units(&format!(r#"HYPERLINK "{url}""#)));
        units.push(0x0014);
        units.extend(encode_utf16_units(label));
        units.push(0x0015);
        units.push(0x000D);
        units.len() as u32 - start
    }

    #[test]
    fn secondary_story_hyperlinks_emit_xmlns_r_and_per_part_rels() {
        let mut units = Vec::new();
        let ccp_text = push_hyperlink_story(&mut units, "https://body.example", "BodyLink");

        let ftn_base = units.len() as u32;
        let ftn_len = push_hyperlink_story(&mut units, "https://ftn.example", "FtnLink");
        units.push(0x000D); // trailing note terminator
        let ccp_ftn = (units.len() as u32) - ftn_base;

        let hdr_base = units.len() as u32;
        let odd_hdr_rel_s = 0u32;
        let odd_hdr_len = push_hyperlink_story(&mut units, "https://hdr.example", "HdrLink");
        let odd_ftr_rel_s = odd_hdr_len;
        let odd_ftr_len = push_hyperlink_story(&mut units, "https://ftr.example", "FtrLink");
        let _ = hdr_base;
        let ccp_hdd = odd_hdr_len + odd_ftr_len;

        let cmt_base = units.len() as u32;
        let cmt_len = push_hyperlink_story(&mut units, "https://cmt.example", "CmtLink");
        units.push(0x000D);
        let ccp_atn = (units.len() as u32) - cmt_base;

        let edn_base = units.len() as u32;
        let edn_len = push_hyperlink_story(&mut units, "https://edn.example", "EdnLink");
        units.push(0x000D);
        let ccp_edn = (units.len() as u32) - edn_base;

        let mut table = Vec::new();
        let plcffnd_ref = append_plcf_u32(&mut table, &[0, 1], 2);
        let plcffnd_txt = append_plcf_u32(&mut table, &[0, ftn_len], 0);
        let plcfand_ref = append_plcf_u32(&mut table, &[0, 1], 30);
        let plcfand_txt = append_plcf_u32(&mut table, &[0, cmt_len], 0);
        let plcfend_ref = append_plcf_u32(&mut table, &[0, 1], 2);
        let plcfend_txt = append_plcf_u32(&mut table, &[0, edn_len], 0);

        // Plcfhdd has 13 CPs covering indices 0..12; index 6 = odd header, index 8 = odd footer.
        let mut hdd_cps = vec![0u32; 13];
        hdd_cps[6] = odd_hdr_rel_s;
        hdd_cps[7] = odd_hdr_rel_s + odd_hdr_len;
        hdd_cps[8] = odd_ftr_rel_s;
        for slot in &mut hdd_cps[9..] {
            *slot = odd_ftr_rel_s + odd_ftr_len;
        }
        let plcfhdd = append_plcf_u32(&mut table, &hdd_cps, 0);

        let fib = WordFib {
            is_ww8: true,
            n_fib: 0x00C1,
            table_stream_name: "1Table",
            f_complex: false,
            ww6_fc_min: 0,
            ww6_fc_mac: 0,
            ccp_text,
            ccp_ftn,
            ccp_hdd,
            ccp_atn,
            ccp_edn,
            stsh: FcLcb::default(),
            plcffnd_ref,
            plcffnd_txt,
            plcfand_ref,
            plcfand_txt,
            plcfsed: FcLcb::default(),
            plcfhdd,
            plcfbte_chpx: FcLcb::default(),
            plcfbte_papx: FcLcb::default(),
            sttbf_ffn: FcLcb::default(),
            dop: FcLcb::default(),
            clx: FcLcb::default(),
            plcfend_ref,
            plcfend_txt,
            plf_lst: FcLcb::default(),
            plf_lfo: FcLcb::default(),
        };

        let text = DocTextStream {
            units,
            pieces: Vec::new(),
        };
        let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).expect("empty formatting catalog");
        let meta = DocCoreMetadata::default();
        let limits = ResourceLimits::DEFAULT;
        let cancel = CancellationToken::new();
        let mut warnings = WarningCollector::new(64);
        let pkg = build_ooxml_from_doc(
            &DocBuildInput {
                fib: &fib,
                table: &table,
                data_stream: &[],
                text: &text,
                fmt: &fmt,
                meta: &meta,
                limits: &limits,
                cancel: &cancel,
            },
            &mut warnings,
        )
        .expect("build package with secondary story hyperlinks");

        pkg.validate_invariants().expect("valid OPC invariants");
        for part in [
            "word/document.xml",
            "word/footnotes.xml",
            "word/endnotes.xml",
            "word/comments.xml",
            "word/header1.xml",
            "word/footer1.xml",
        ] {
            assert!(
                pkg.part(&PartId::new(part).expect("valid part id"))
                    .is_some(),
                "missing expected part `{part}`"
            );
        }

        let ext = pkg.external_targets();
        for (owner, url) in [
            ("word/document.xml", "https://body.example"),
            ("word/footnotes.xml", "https://ftn.example"),
            ("word/endnotes.xml", "https://edn.example"),
            ("word/comments.xml", "https://cmt.example"),
            ("word/header1.xml", "https://hdr.example"),
            ("word/footer1.xml", "https://ftr.example"),
        ] {
            assert!(
                ext.iter().any(|rec| {
                    rec.owner.as_ref().map(PartId::as_str) == Some(owner)
                        && rec.rel_type == REL_TYPE_HYPERLINK
                        && rec.raw_target == url
                }),
                "expected external hyperlink `{url}` owned by `{owner}` in {ext:?}"
            );
        }
    }

    #[test]
    fn sanitizes_forbidden_xml_control_chars_in_styles_numbering_and_rels() {
        use super::{
            DocFormattingCatalog, WordFib, build_doc_rels_xml, build_numbering_xml,
            build_styles_xml,
        };
        use crate::doc::sprm::{DocListLevel, DocStyleEntry};

        let fib = WordFib {
            is_ww8: true,
            n_fib: 0x00C1,
            table_stream_name: "1Table",
            f_complex: false,
            ww6_fc_min: 0,
            ww6_fc_mac: 0,
            ccp_text: 0,
            ccp_ftn: 0,
            ccp_hdd: 0,
            ccp_atn: 0,
            ccp_edn: 0,
            stsh: FcLcb::default(),
            plcffnd_ref: FcLcb::default(),
            plcffnd_txt: FcLcb::default(),
            plcfand_ref: FcLcb::default(),
            plcfand_txt: FcLcb::default(),
            plcfsed: FcLcb::default(),
            plcfhdd: FcLcb::default(),
            plcfbte_chpx: FcLcb::default(),
            plcfbte_papx: FcLcb::default(),
            sttbf_ffn: FcLcb::default(),
            dop: FcLcb::default(),
            clx: FcLcb::default(),
            plcfend_ref: FcLcb::default(),
            plcfend_txt: FcLcb::default(),
            plf_lst: FcLcb::default(),
            plf_lfo: FcLcb::default(),
        };
        let mut fmt =
            DocFormattingCatalog::parse(&[], &[], &[], &fib).expect("empty formatting catalog");
        fmt.styles.insert(
            20,
            DocStyleEntry {
                istd: 20,
                sti: 0x0FFE,
                based_on: None,
                is_para: true,
                name: "Bad\x0BName\x1F".to_owned(),
                pap: DocParaProps::default(),
                chp: Default::default(),
            },
        );
        fmt.lists.lists.insert(
            7,
            vec![DocListLevel {
                nfc: 0,
                start_at: 1,
                text: "\u{0000}.\x0B\x0C".to_owned(),
                ..DocListLevel::default()
            }],
        );
        fmt.lists.lfo_to_lsid.push(7);

        let mut warnings = WarningCollector::new(32);
        let styles_xml = build_styles_xml(&fmt, &mut warnings).expect("styles XML sanitized");
        assert!(styles_xml.contains("BadName"));
        let num_xml = build_numbering_xml(&fmt, &mut warnings)
            .expect("numbering XML sanitized")
            .expect("numbering present");
        assert!(num_xml.contains("%1.") || num_xml.contains("1."));
        let rels = vec![(
            "rId1".to_owned(),
            REL_TYPE_HYPERLINK.to_owned(),
            "https://example.com/\x0Bbad".to_owned(),
            true,
        )];
        let rels_xml = build_doc_rels_xml(&rels, &mut warnings).expect("rels XML sanitized");
        assert!(rels_xml.contains("https://example.com/bad"));
        let built_warnings = warnings.into_warnings();
        assert_eq!(built_warnings.len(), 3);
        assert!(
            built_warnings
                .iter()
                .all(|w| w.kind == ImportWarningKind::Repair)
        );
    }

    #[test]
    fn write_ppr_xml_emits_tabs_element_for_doc_tab_stops() {
        use super::write_ppr_xml;
        use crate::doc::sprm::{DocParaProps, DocTabStop};

        let pp = DocParaProps {
            tab_stops: vec![
                DocTabStop {
                    pos_twips: 2880,
                    jc: 0,
                    leader: 0,
                },
                DocTabStop {
                    pos_twips: 8640,
                    jc: 2,
                    leader: 1,
                },
            ],
            ..DocParaProps::default()
        };
        let mut out = String::new();
        write_ppr_xml(&pp, &BTreeMap::new(), None, None, &mut out);
        assert_eq!(
            out,
            r#"<w:pPr><w:tabs><w:tab w:val="left" w:pos="2880"/><w:tab w:val="right" w:pos="8640" w:leader="dot"/></w:tabs></w:pPr>"#
        );
    }

    #[test]
    fn build_styles_xml_emits_normal_based_on_and_style_ppr_fields() {
        use super::{DocFormattingCatalog, build_styles_xml};
        use crate::doc::sprm::{DocParaProps, DocStyleEntry, DocTabStop};

        let fib = WordFib {
            is_ww8: true,
            n_fib: 0x00C1,
            table_stream_name: "1Table",
            f_complex: false,
            ww6_fc_min: 0,
            ww6_fc_mac: 0,
            ccp_text: 0,
            ccp_ftn: 0,
            ccp_hdd: 0,
            ccp_atn: 0,
            ccp_edn: 0,
            stsh: FcLcb::default(),
            plcffnd_ref: FcLcb::default(),
            plcffnd_txt: FcLcb::default(),
            plcfand_ref: FcLcb::default(),
            plcfand_txt: FcLcb::default(),
            plcfsed: FcLcb::default(),
            plcfhdd: FcLcb::default(),
            plcfbte_chpx: FcLcb::default(),
            plcfbte_papx: FcLcb::default(),
            sttbf_ffn: FcLcb::default(),
            dop: FcLcb::default(),
            clx: FcLcb::default(),
            plcfend_ref: FcLcb::default(),
            plcfend_txt: FcLcb::default(),
            plf_lst: FcLcb::default(),
            plf_lfo: FcLcb::default(),
        };
        let mut fmt =
            DocFormattingCatalog::parse(&[], &[], &[], &fib).expect("empty formatting catalog");
        fmt.styles.insert(
            0,
            DocStyleEntry {
                istd: 0,
                sti: 0,
                based_on: None,
                is_para: true,
                name: "Normal".to_owned(),
                pap: DocParaProps {
                    jc: Some(3),
                    space_after_twips: Some(160),
                    ..DocParaProps::default()
                },
                chp: Default::default(),
            },
        );
        fmt.styles.insert(
            1,
            DocStyleEntry {
                istd: 1,
                sti: 1,
                based_on: Some(0),
                is_para: true,
                name: "Heading 1".to_owned(),
                pap: DocParaProps {
                    jc: Some(1),
                    left_indent_twips: Some(360),
                    tab_stops: vec![DocTabStop {
                        pos_twips: 9000,
                        jc: 2,
                        leader: 1,
                    }],
                    ..DocParaProps::default()
                },
                chp: Default::default(),
            },
        );
        let mut warnings = WarningCollector::new(16);
        let xml = build_styles_xml(&fmt, &mut warnings).expect("styles xml");
        assert!(xml.contains(
            r#"<w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/><w:pPr><w:spacing w:after="160"/><w:jc w:val="both"/></w:pPr></w:style>"#
        ));
        assert!(xml.contains(
            r#"<w:style w:type="paragraph" w:styleId="Heading1"><w:name w:val="Heading 1"/><w:basedOn w:val="Normal"/><w:pPr><w:tabs><w:tab w:val="right" w:pos="9000" w:leader="dot"/></w:tabs><w:ind w:left="360"/><w:jc w:val="center"/><w:outlineLvl w:val="0"/></w:pPr></w:style>"#
        ));
    }

    #[test]
    fn render_table_group_unifies_grid_edges_and_emits_grid_span_for_merged_rows() {
        use super::{DocFormattingCatalog, DocInlineItem, DocParagraph, render_table_group};
        use crate::doc::sprm::{DocCharProps, DocParaProps};

        let fib = WordFib {
            is_ww8: true,
            n_fib: 0x00C1,
            table_stream_name: "1Table",
            f_complex: false,
            ww6_fc_min: 0,
            ww6_fc_mac: 0,
            ccp_text: 0,
            ccp_ftn: 0,
            ccp_hdd: 0,
            ccp_atn: 0,
            ccp_edn: 0,
            stsh: FcLcb::default(),
            plcffnd_ref: FcLcb::default(),
            plcffnd_txt: FcLcb::default(),
            plcfand_ref: FcLcb::default(),
            plcfand_txt: FcLcb::default(),
            plcfsed: FcLcb::default(),
            plcfhdd: FcLcb::default(),
            plcfbte_chpx: FcLcb::default(),
            plcfbte_papx: FcLcb::default(),
            sttbf_ffn: FcLcb::default(),
            dop: FcLcb::default(),
            clx: FcLcb::default(),
            plcfend_ref: FcLcb::default(),
            plcfend_txt: FcLcb::default(),
            plf_lst: FcLcb::default(),
            plf_lfo: FcLcb::default(),
        };
        let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).expect("empty formatting catalog");
        let make_cell = |text: &str| DocParagraph {
            para_props: DocParaProps {
                in_table: true,
                ..DocParaProps::default()
            },
            mark_chp: None,
            runs: vec![DocInlineItem::Text {
                text: text.to_owned(),
                chp: DocCharProps::default(),
            }],
            sect_pr: None,
            ends_cell: true,
        };
        let make_ttp = |edges: Vec<i32>| DocParagraph {
            para_props: DocParaProps {
                in_table: true,
                is_ttp: true,
                table_col_edges_twips: edges,
                ..DocParaProps::default()
            },
            mark_chp: None,
            sect_pr: None,
            runs: Vec::new(),
            ends_cell: false,
        };

        let paras = vec![
            make_cell("HeaderSpan4"),
            make_ttp(vec![0, 6769]),
            make_cell("C0"),
            make_cell("C1"),
            make_cell("C2"),
            make_cell("C3"),
            make_ttp(vec![0, 1276, 2936, 4736, 6769]),
        ];
        let mut out = String::new();
        let mut warnings = WarningCollector::new(16);
        render_table_group(&paras, &BTreeMap::new(), &fmt, &mut out, &mut warnings)
            .expect("unified grid table");
        assert!(out.contains(r#"<w:tblW w:w="6769" w:type="dxa"/>"#));
        assert!(out.contains(
            r#"<w:tblGrid><w:gridCol w:w="1276"/><w:gridCol w:w="1660"/><w:gridCol w:w="1800"/><w:gridCol w:w="2033"/></w:tblGrid>"#
        ));
        assert!(out.contains(r#"<w:gridSpan w:val="4"/>"#));
    }

    #[test]
    fn render_table_group_emits_row_height_vmerge_valign_flags_and_jc() {
        use crate::doc::sprm::{DocCharProps, DocParaProps, DocTableCellProps};

        let fib = WordFib {
            is_ww8: true,
            n_fib: 0x00C1,
            table_stream_name: "1Table",
            f_complex: false,
            ww6_fc_min: 0,
            ww6_fc_mac: 0,
            ccp_text: 0,
            ccp_ftn: 0,
            ccp_hdd: 0,
            ccp_atn: 0,
            ccp_edn: 0,
            stsh: FcLcb::default(),
            plcffnd_ref: FcLcb::default(),
            plcffnd_txt: FcLcb::default(),
            plcfand_ref: FcLcb::default(),
            plcfand_txt: FcLcb::default(),
            plcfsed: FcLcb::default(),
            plcfhdd: FcLcb::default(),
            plcfbte_chpx: FcLcb::default(),
            plcfbte_papx: FcLcb::default(),
            sttbf_ffn: FcLcb::default(),
            dop: FcLcb::default(),
            clx: FcLcb::default(),
            plcfend_ref: FcLcb::default(),
            plcfend_txt: FcLcb::default(),
            plf_lst: FcLcb::default(),
            plf_lfo: FcLcb::default(),
        };
        let fmt =
            DocFormattingCatalog::parse(&[], &[], &[], &fib).expect("empty formatting catalog");
        let make_cell = |text: &str| DocParagraph {
            para_props: DocParaProps {
                in_table: true,
                ..DocParaProps::default()
            },
            mark_chp: None,
            runs: vec![DocInlineItem::Text {
                text: text.to_owned(),
                chp: DocCharProps::default(),
            }],
            sect_pr: None,
            ends_cell: true,
        };
        let paras = vec![
            make_cell("Merged"),
            make_cell("Val"),
            DocParagraph {
                para_props: DocParaProps {
                    in_table: true,
                    is_ttp: true,
                    table_col_edges_twips: vec![1200, 3200, 5200],
                    table_row_height_twips: Some(-1440),
                    table_cant_split: true,
                    table_header: true,
                    table_jc: Some(1),
                    table_cell_props: vec![
                        DocTableCellProps {
                            vmerge: Some(true),
                            valign: Some(1),
                            ..DocTableCellProps::default()
                        },
                        DocTableCellProps {
                            vmerge: None,
                            valign: Some(2),
                            ..DocTableCellProps::default()
                        },
                    ],
                    ..DocParaProps::default()
                },
                mark_chp: None,
                sect_pr: None,
                runs: Vec::new(),
                ends_cell: false,
            },
            make_cell(""),
            make_cell("Next"),
            DocParagraph {
                para_props: DocParaProps {
                    in_table: true,
                    is_ttp: true,
                    table_col_edges_twips: vec![0, 3200, 5200],
                    table_row_height_twips: Some(2400),
                    table_jc: Some(1),
                    table_cell_props: vec![
                        DocTableCellProps {
                            vmerge: Some(false),
                            valign: None,
                            ..DocTableCellProps::default()
                        },
                        DocTableCellProps::default(),
                    ],
                    ..DocParaProps::default()
                },
                mark_chp: None,
                sect_pr: None,
                runs: Vec::new(),
                ends_cell: false,
            },
        ];
        let mut out = String::new();
        let mut warnings = WarningCollector::new(16);
        render_table_group(&paras, &BTreeMap::new(), &fmt, &mut out, &mut warnings)
            .expect("table row/cell props rendered");
        assert!(out.contains(r#"<w:tblPr><w:tblW w:w="5200" w:type="dxa"/><w:jc w:val="center"/><w:tblBorders>"#));
        assert!(!out.contains("<w:tblInd"));
        assert!(out.contains(r#"<w:trPr><w:gridBefore w:val="1"/><w:cantSplit/><w:trHeight w:val="1440" w:hRule="exact"/><w:tblHeader/><w:jc w:val="center"/></w:trPr>"#));
        assert!(out.contains(r#"<w:trHeight w:val="2400" w:hRule="atLeast"/>"#));
        assert!(out.contains(r#"<w:vMerge w:val="restart"/><w:vAlign w:val="center"/></w:tcPr>"#));
        assert!(out.contains(r#"<w:vAlign w:val="bottom"/></w:tcPr>"#));
        assert!(out.contains(r#"<w:vMerge/></w:tcPr>"#));
    }

    #[test]
    fn builds_multi_section_doc_with_inline_sectpr_header_once_and_non_section_page_breaks() {
        use rocx_contracts::{PartId, ResourceLimits};

        use crate::doc::sprm::{DocSectionProps, DocSectionRange};

        // Story CPs:
        // "Sec1\x0C" (0..5: 0x0C at cp=4 is section break 0)
        // "Mid\x0CPage\x0D" (5..14: 0x0C at cp=8 is ordinary page break; 0x0D at cp=13)
        // "Sec2Land\x0D" (14..23: trailing section 1 is landscape)
        let story = "Sec1\u{000C}Mid\u{000C}Page\rSec2Land\r";
        let units: Vec<u16> = story.encode_utf16().collect();
        let pieces: Vec<_> = (0..u32::try_from(units.len()).unwrap())
            .map(|cp| crate::doc::text::TextPiece {
                cp_start: cp,
                cp_end: cp + 1,
                fc_start: cp,
                compressed: true,
            })
            .collect();

        // Build PlcfHdd + header text right after body text so header_xml is produced cleanly.
        let full_units: Vec<u16> = format!("{story}Hdr\r").encode_utf16().collect();
        let body_len = u32::try_from(units.len()).unwrap();
        let hdr_len = u32::try_from(full_units.len()).unwrap() - body_len;
        let mut hdd_table = Vec::new();
        // 10 CPs (indices 0..=9), index 6 = 0..hdr_len
        for i in 0..=9 {
            let v = if i <= 6 { 0u32 } else { hdr_len };
            hdd_table.extend_from_slice(&v.to_le_bytes());
        }

        let sec0 = DocSectionProps {
            width_twips: 11_906,
            height_twips: 16_838,
            landscape: false,
            bkc: 2,
            ..DocSectionProps::default()
        };
        let sec1 = DocSectionProps {
            width_twips: 16_838,
            height_twips: 11_906,
            landscape: true,
            bkc: 0,
            ..DocSectionProps::default()
        };
        let fib = WordFib {
            is_ww8: true,
            n_fib: 0x00C1,
            table_stream_name: "1Table",
            f_complex: false,
            ww6_fc_min: 0,
            ww6_fc_mac: 0,
            ccp_text: body_len,
            ccp_ftn: 0,
            ccp_hdd: hdr_len,
            ccp_atn: 0,
            ccp_edn: 0,
            stsh: FcLcb::default(),
            plcffnd_ref: FcLcb::default(),
            plcffnd_txt: FcLcb::default(),
            plcfand_ref: FcLcb::default(),
            plcfand_txt: FcLcb::default(),
            plcfsed: FcLcb::default(),
            plcfhdd: FcLcb {
                fc: 0,
                lcb: u32::try_from(hdd_table.len()).unwrap(),
            },
            plcfbte_chpx: FcLcb::default(),
            plcfbte_papx: FcLcb::default(),
            sttbf_ffn: FcLcb::default(),
            dop: FcLcb::default(),
            clx: FcLcb::default(),
            plcfend_ref: FcLcb::default(),
            plcfend_txt: FcLcb::default(),
            plf_lst: FcLcb::default(),
            plf_lfo: FcLcb::default(),
        };
        let mut fmt =
            DocFormattingCatalog::parse(&[], &[], &[], &fib).expect("empty formatting catalog");
        fmt.section = sec0;
        fmt.sections = vec![
            DocSectionRange {
                end_cp: 5,
                props: sec0,
            },
            DocSectionRange {
                end_cp: body_len,
                props: sec1,
            },
        ];

        let text = DocTextStream {
            units: full_units,
            pieces,
        };
        let meta = DocCoreMetadata::default();
        let limits = ResourceLimits::DEFAULT;
        let cancel = CancellationToken::new();
        let mut warnings = WarningCollector::new(32);
        let pkg = build_ooxml_from_doc(
            &DocBuildInput {
                fib: &fib,
                table: &hdd_table,
                data_stream: &[],
                text: &text,
                fmt: &fmt,
                meta: &meta,
                limits: &limits,
                cancel: &cancel,
            },
            &mut warnings,
        )
        .expect("multi-section DOC package builds cleanly");
        pkg.validate_invariants().expect("valid OPC invariants");

        let doc_bytes = rocx_store::serialize_ooxml_part(
            pkg.part(&PartId::new("word/document.xml").unwrap()).unwrap(),
        )
        .unwrap();
        let xml = std::str::from_utf8(&doc_bytes).unwrap();
        assert_eq!(xml.matches("<w:sectPr>").count(), 2);
        assert_eq!(xml.matches("<w:headerReference").count(), 1);
        assert_eq!(xml.matches(r#"<w:br w:type="page"/>"#).count(), 1);
        assert!(xml.contains(r#"<w:pPr><w:sectPr><w:headerReference"#));
        assert!(xml.contains(r#"<w:type w:val="continuous"/>"#));
        assert!(xml.contains(r#"w:orient="landscape""#));
    }

    #[test]
    fn write_ppr_and_sectpr_emit_line_spacing_and_section_margins() {
        use super::{write_ppr_xml, write_sect_pr_xml};
        use crate::doc::sprm::{DocParaProps, DocSectionProps};

        for (raw, expected) in [
            (Some((360, 1)), r#"w:line="360" w:lineRule="auto""#),
            (Some((300, 0)), r#"w:line="300" w:lineRule="atLeast""#),
            (Some((-240, 0)), r#"w:line="240" w:lineRule="exact""#),
            (Some((i16::MIN, 0)), r#"w:line="32768" w:lineRule="exact""#),
        ] {
            let pp = DocParaProps {
                space_before_twips: Some(120),
                space_after_twips: Some(80),
                line_spacing_raw: raw,
                ..DocParaProps::default()
            };
            let mut out = String::new();
            write_ppr_xml(&pp, &BTreeMap::new(), None, None, &mut out);
            assert!(
                out.contains(&format!(
                    r#"<w:spacing w:before="120" w:after="80" {expected}/>"#
                )),
                "unexpected pPr output for {raw:?}: {out}"
            );
        }

        let zero_pp = DocParaProps {
            line_spacing_raw: Some((0, 0)),
            ..DocParaProps::default()
        };
        let mut zero_out = String::new();
        write_ppr_xml(&zero_pp, &BTreeMap::new(), None, None, &mut zero_out);
        assert!(zero_out.is_empty());

        let sec = DocSectionProps {
            mar_top: 1000,
            mar_bottom: 1200,
            mar_header: 567,
            mar_footer: 425,
            ..DocSectionProps::default()
        };
        let mut sec_out = String::new();
        write_sect_pr_xml(&sec, None, None, &mut sec_out);
        assert!(sec_out.contains(
            r#"<w:pgMar w:top="1000" w:right="1440" w:bottom="1200" w:left="1440" w:header="567" w:footer="425" w:gutter="0"/>"#
        ));

        let mismatched_land = DocSectionProps {
            width_twips: 8419,
            height_twips: 11906,
            landscape: true,
            ..DocSectionProps::default()
        };
        let mut land_out = String::new();
        write_sect_pr_xml(&mismatched_land, None, None, &mut land_out);
        assert!(land_out.contains(r#"<w:pgSz w:w="8419" w:h="11906"/>"#));
        assert!(!land_out.contains(r#"w:orient="landscape""#));

        let true_land = DocSectionProps {
            width_twips: 16838,
            height_twips: 11906,
            landscape: true,
            ..DocSectionProps::default()
        };
        let mut true_land_out = String::new();
        write_sect_pr_xml(&true_land, None, None, &mut true_land_out);
        assert!(true_land_out.contains(r#"<w:pgSz w:w="16838" w:h="11906" w:orient="landscape"/>"#));
    }

    #[test]
    fn build_numbering_xml_emits_schema_ordered_lvl_ppr_tabs_and_bullets() {
        use super::{DocFormattingCatalog, WordFib, build_numbering_xml};
        use crate::doc::sprm::{DocListLevel, DocParaProps, DocTabStop};

        let fib = WordFib {
            is_ww8: false,
            n_fib: 0,
            table_stream_name: "1Table",
            f_complex: false,
            ww6_fc_min: 0,
            ww6_fc_mac: 0,
            ccp_text: 0,
            ccp_ftn: 0,
            ccp_hdd: 0,
            ccp_atn: 0,
            ccp_edn: 0,
            stsh: FcLcb::default(),
            plcffnd_ref: FcLcb::default(),
            plcffnd_txt: FcLcb::default(),
            plcfand_ref: FcLcb::default(),
            plcfand_txt: FcLcb::default(),
            plcfsed: FcLcb::default(),
            plcfhdd: FcLcb::default(),
            plcfbte_chpx: FcLcb::default(),
            plcfbte_papx: FcLcb::default(),
            sttbf_ffn: FcLcb::default(),
            dop: FcLcb::default(),
            clx: FcLcb::default(),
            plcfend_ref: FcLcb::default(),
            plcfend_txt: FcLcb::default(),
            plf_lst: FcLcb::default(),
            plf_lfo: FcLcb::default(),
        };
        let mut fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
        fmt.lists.lists.insert(
            42,
            vec![
                DocListLevel {
                    nfc: 1,
                    start_at: 2,
                    jc: 2,
                    ixch_follow: 1,
                    text: "\u{0000}.\u{0001}".to_owned(),
                    pap: DocParaProps {
                        left_indent_twips: Some(1391),
                        first_indent_twips: Some(-180),
                        tab_stops: vec![DocTabStop {
                            pos_twips: 1391,
                            jc: 6,
                            leader: 0,
                        }],
                        ..DocParaProps::default()
                    },
                },
                DocListLevel {
                    nfc: 23,
                    start_at: 1,
                    jc: 0,
                    ixch_follow: 2,
                    text: "\u{F0B7}".to_owned(),
                    pap: DocParaProps {
                        left_indent_twips: Some(720),
                        first_indent_twips: Some(-360),
                        ..DocParaProps::default()
                    },
                },
            ],
        );
        fmt.lists.lfo_to_lsid.push(42);

        let mut warnings = WarningCollector::new(16);
        let xml = build_numbering_xml(&fmt, &mut warnings)
            .unwrap()
            .expect("numbering xml present");
        assert!(xml.contains(
            r#"<w:lvl w:ilvl="0"><w:start w:val="2"/><w:numFmt w:val="upperRoman"/><w:suff w:val="space"/><w:lvlText w:val="%1.%2"/><w:lvlJc w:val="right"/><w:pPr><w:tabs><w:tab w:val="num" w:pos="1391"/></w:tabs><w:ind w:left="1391" w:hanging="180"/></w:pPr></w:lvl>"#
        ));
        assert!(xml.contains(
            r#"<w:lvl w:ilvl="1"><w:start w:val="1"/><w:numFmt w:val="bullet"/><w:suff w:val="nothing"/><w:lvlText w:val="•"/><w:lvlJc w:val="left"/><w:pPr><w:ind w:left="720" w:hanging="360"/></w:pPr></w:lvl>"#
        ));
    }

    #[test]
    fn emits_clear_tab_floating_tblp_pr_and_splits_style_name_aliases() {
        use super::{
            DocFormattingCatalog, DocInlineItem, DocParagraph, WordFib, build_styles_xml,
            render_table_group, write_ppr_xml, write_tblp_pr_xml,
        };
        use crate::doc::sprm::{
            DocCharProps, DocParaProps, DocStyleEntry, DocTabStop, DocTableFloatProps,
        };

        // 1) Clear tab stop (jc=5) omits leader and emits w:val="clear".
        let pp = DocParaProps {
            tab_stops: vec![
                DocTabStop {
                    pos_twips: 4320,
                    jc: 5,
                    leader: 1,
                },
                DocTabStop {
                    pos_twips: 8640,
                    jc: 2,
                    leader: 1,
                },
            ],
            ..DocParaProps::default()
        };
        let mut ppr_out = String::new();
        write_ppr_xml(&pp, &BTreeMap::new(), None, None, &mut ppr_out);
        assert!(ppr_out.contains(
            r#"<w:tabs><w:tab w:val="clear" w:pos="4320"/><w:tab w:val="right" w:pos="8640" w:leader="dot"/></w:tabs>"#
        ));

        // 2) Floating table emits <w:tblpPr .../> immediately before <w:tblW .../> for numeric & symbolic specs.
        let mut sym_out = String::new();
        write_tblp_pr_xml(
            DocTableFloatProps {
                pc: Some(0x50), // horzAnchor=margin (1), vertAnchor=page (1)
                dxa_abs: Some(-8),
                dya_abs: Some(-12),
                left_from_text: Some(180),
                top_from_text: None,
                right_from_text: Some(180),
                bottom_from_text: Some(-1),
            },
            &mut sym_out,
        );
        assert_eq!(
            sym_out,
            r#"<w:tblpPr w:leftFromText="180" w:rightFromText="180" w:vertAnchor="page" w:horzAnchor="margin" w:tblpXSpec="right" w:tblpYSpec="bottom"/>"#
        );

        let fib = WordFib {
            is_ww8: false,
            n_fib: 0,
            table_stream_name: "1Table",
            f_complex: false,
            ww6_fc_min: 0,
            ww6_fc_mac: 0,
            ccp_text: 0,
            ccp_ftn: 0,
            ccp_hdd: 0,
            ccp_atn: 0,
            ccp_edn: 0,
            stsh: FcLcb::default(),
            plcffnd_ref: FcLcb::default(),
            plcffnd_txt: FcLcb::default(),
            plcfand_ref: FcLcb::default(),
            plcfand_txt: FcLcb::default(),
            plcfsed: FcLcb::default(),
            plcfhdd: FcLcb::default(),
            plcfbte_chpx: FcLcb::default(),
            plcfbte_papx: FcLcb::default(),
            sttbf_ffn: FcLcb::default(),
            dop: FcLcb::default(),
            clx: FcLcb::default(),
            plcfend_ref: FcLcb::default(),
            plcfend_txt: FcLcb::default(),
            plf_lst: FcLcb::default(),
            plf_lfo: FcLcb::default(),
        };
        let mut fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
        let paras = vec![
            DocParagraph {
                para_props: DocParaProps {
                    in_table: true,
                    ..DocParaProps::default()
                },
                mark_chp: None,
                ends_cell: true,
                sect_pr: None,
                runs: vec![DocInlineItem::Text {
                    text: "Date Revised:".to_owned(),
                    chp: DocCharProps::default(),
                }],
            },
            DocParagraph {
                para_props: DocParaProps {
                    in_table: true,
                    is_ttp: true,
                    table_col_edges_twips: vec![-108, 1163],
                    table_col_widths_twips: vec![1271],
                    table_float: DocTableFloatProps {
                        pc: Some(0xA0),
                        dxa_abs: Some(7921),
                        dya_abs: Some(6029),
                        left_from_text: Some(180),
                        ..DocTableFloatProps::default()
                    },
                    ..DocParaProps::default()
                },
                mark_chp: None,
                ends_cell: false,
                sect_pr: None,
                runs: Vec::new(),
            },
        ];
        let mut warnings = WarningCollector::new(16);
        let mut tbl_out = String::new();
        render_table_group(&paras, &fmt.styles, &fmt, &mut tbl_out, &mut warnings).unwrap();
        assert!(tbl_out.starts_with(
            r#"<w:tbl><w:tblPr><w:tblpPr w:leftFromText="180" w:vertAnchor="text" w:horzAnchor="page" w:tblpX="7921" w:tblpY="6029"/><w:tblW w:w="1271" w:type="dxa"/>"#
        ));

        // 3) Comma-separated style names split into <w:name> + <w:aliases>.
        fmt.styles.insert(
            15,
            DocStyleEntry {
                istd: 15,
                sti: 0x0FFE,
                based_on: None,
                is_para: true,
                name: "List Paragraph,Parágrafo".to_owned(),
                pap: DocParaProps::default(),
                chp: DocCharProps::default(),
            },
        );
        fmt.styles.insert(
            16,
            DocStyleEntry {
                istd: 16,
                sti: 0x0FFE,
                based_on: None,
                is_para: true,
                name: ",OnlyAlias".to_owned(),
                pap: DocParaProps::default(),
                chp: DocCharProps::default(),
            },
        );
        let styles_xml = build_styles_xml(&fmt, &mut warnings).unwrap();
        assert!(
            styles_xml.contains(r#"<w:name w:val="List Paragraph"/><w:aliases w:val="Parágrafo"/>"#)
        );
        assert!(styles_xml.contains(
            r#"<w:style w:type="paragraph" w:styleId="OnlyAlias"><w:name w:val="OnlyAlias"/><w:aliases w:val="OnlyAlias"/>"#
        ));
    }

    #[test]
    fn emits_section_cols_and_column_break_characters() {
        use super::{DocBreakKind, DocFormattingCatalog, DocInlineItem, DocParagraph, WordFib, render_paragraph, write_sect_pr_xml};
        use crate::doc::sprm::{DocParaProps, DocSectionProps};

        let sec = DocSectionProps {
            col_count: 2,
            col_space: 425,
            col_sep: true,
            ..DocSectionProps::default()
        };
        let mut sect_out = String::new();
        write_sect_pr_xml(&sec, None, None, &mut sect_out);
        assert!(sect_out.ends_with(r#"<w:cols w:num="2" w:space="425" w:sep="1"/></w:sectPr>"#));

        // Single-column default omits <w:cols>.
        let mut single_out = String::new();
        write_sect_pr_xml(&DocSectionProps::default(), None, None, &mut single_out);
        assert!(!single_out.contains("<w:cols"));

        // Column break item renders <w:br w:type="column"/>.
        let fib = WordFib {
            is_ww8: false,
            n_fib: 0,
            table_stream_name: "1Table",
            f_complex: false,
            ww6_fc_min: 0,
            ww6_fc_mac: 0,
            ccp_text: 0,
            ccp_ftn: 0,
            ccp_hdd: 0,
            ccp_atn: 0,
            ccp_edn: 0,
            stsh: FcLcb::default(),
            plcffnd_ref: FcLcb::default(),
            plcffnd_txt: FcLcb::default(),
            plcfand_ref: FcLcb::default(),
            plcfand_txt: FcLcb::default(),
            plcfsed: FcLcb::default(),
            plcfhdd: FcLcb::default(),
            plcfbte_chpx: FcLcb::default(),
            plcfbte_papx: FcLcb::default(),
            sttbf_ffn: FcLcb::default(),
            dop: FcLcb::default(),
            clx: FcLcb::default(),
            plcfend_ref: FcLcb::default(),
            plcfend_txt: FcLcb::default(),
            plf_lst: FcLcb::default(),
            plf_lfo: FcLcb::default(),
        };
        let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
        let para = DocParagraph {
            para_props: DocParaProps::default(),
            mark_chp: None,
            ends_cell: false,
            sect_pr: None,
            runs: vec![DocInlineItem::Break(DocBreakKind::Column)],
        };
        let mut p_out = String::new();
        let mut warnings = WarningCollector::new(8);
        let style_ids = super::build_style_id_map(&fmt.styles);
        render_paragraph(&para, &style_ids, &fmt, None, &mut p_out, &mut warnings).unwrap();
        assert_eq!(p_out, r#"<w:p><w:r><w:br w:type="column"/></w:r></w:p>"#);
    }

    fn make_table_para(text: &str, mut props: DocParaProps, ends_cell: bool) -> DocParagraph {
        props.in_table = true;
        let runs = if text.is_empty() {
            Vec::new()
        } else {
            vec![DocInlineItem::Text {
                text: text.to_string(),
                chp: DocCharProps::default(),
            }]
        };
        DocParagraph {
            para_props: props,
            mark_chp: None,
            ends_cell,
            sect_pr: None,
            runs,
        }
    }

    fn empty_test_fib() -> WordFib {
        WordFib {
            is_ww8: true,
            n_fib: 0x00C1,
            table_stream_name: "1Table",
            f_complex: false,
            ww6_fc_min: 0,
            ww6_fc_mac: 0,
            ccp_text: 0,
            ccp_ftn: 0,
            ccp_hdd: 0,
            ccp_atn: 0,
            ccp_edn: 0,
            stsh: FcLcb::default(),
            plcffnd_ref: FcLcb::default(),
            plcffnd_txt: FcLcb::default(),
            plcfand_ref: FcLcb::default(),
            plcfand_txt: FcLcb::default(),
            plcfsed: FcLcb::default(),
            plcfhdd: FcLcb::default(),
            plcfbte_chpx: FcLcb::default(),
            plcfbte_papx: FcLcb::default(),
            sttbf_ffn: FcLcb::default(),
            dop: FcLcb::default(),
            clx: FcLcb::default(),
            plcfend_ref: FcLcb::default(),
            plcfend_txt: FcLcb::default(),
            plf_lst: FcLcb::default(),
            plf_lfo: FcLcb::default(),
        }
    }

    #[test]
    fn render_table_group_reconstructs_nested_table_inside_outer_cell_with_trailing_para() {
        let fib = empty_test_fib();
        let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
        let paras = vec![
            make_table_para("OuterLeft", DocParaProps { itap: 1, ..Default::default() }, true),
            make_table_para(
                "InnerA",
                DocParaProps {
                    itap: 2,
                    is_inner_table_cell: true,
                    ..Default::default()
                },
                false,
            ),
            make_table_para(
                "InnerB",
                DocParaProps {
                    itap: 2,
                    is_inner_table_cell: true,
                    ..Default::default()
                },
                false,
            ),
            make_table_para(
                "",
                DocParaProps {
                    itap: 2,
                    is_inner_table_cell: true,
                    is_inner_ttp: true,
                    table_col_edges_twips: vec![0, 1500, 3000],
                    ..Default::default()
                },
                false,
            ),
            // No trailing depth-1 para before outer row end: must emit <w:p/> after inner </w:tbl>
            make_table_para(
                "",
                DocParaProps {
                    itap: 1,
                    is_ttp: true,
                    table_col_edges_twips: vec![0, 4000, 8000],
                    ..Default::default()
                },
                true,
            ),
        ];
        let mut out = String::new();
        let mut warnings = WarningCollector::new(8);
        render_table_group(&paras, &fmt.styles, &fmt, &mut out, &mut warnings).unwrap();
        assert_eq!(out.matches("<w:tbl>").count(), 2);
        assert!(out.contains("OuterLeft"));
        assert!(out.contains(r#"<w:gridCol w:w="1500"/><w:gridCol w:w="1500"/>"#));
        assert!(out.contains("InnerA"));
        assert!(out.contains("InnerB"));
        assert!(out.contains("</w:tbl><w:p/></w:tc>"));
    }

    #[test]
    fn render_table_group_falls_back_to_paragraphs_beyond_max_nesting_depth() {
        let fib = empty_test_fib();
        let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
        let paras = [make_table_para(
            "DeepText",
            DocParaProps {
                itap: MAX_DOC_NESTED_TABLE_DEPTH + 2,
                is_inner_table_cell: true,
                ..Default::default()
            },
            false,
        )];
        let para_refs: Vec<&DocParagraph> = paras.iter().collect();
        let style_ids = super::build_style_id_map(&fmt.styles);
        let ctx = TableRenderCtx {
            style_ids: &style_ids,
            fmt: &fmt,
            depth: MAX_DOC_NESTED_TABLE_DEPTH,
        };
        let mut out = String::new();
        let mut warnings = WarningCollector::new(8);
        render_table_group_at_depth(&para_refs, &ctx, &mut out, &mut warnings).unwrap();
        assert_eq!(out.matches("<w:tbl>").count(), 1);
        assert!(out.contains("DeepText"));
    }

    #[test]
    fn colliding_ww8_style_ids_disambiguate_consistently_between_styles_and_ppr() {
        let fib = empty_test_fib();
        let mut fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
        fmt.styles.insert(
            37,
            crate::doc::sprm::DocStyleEntry {
                istd: 37,
                sti: 0x0FFE,
                based_on: Some(0),
                is_para: true,
                name: "正文文本 2".to_owned(),
                pap: DocParaProps {
                    jc: Some(1), // centered
                    ..Default::default()
                },
                chp: DocCharProps::default(),
            },
        );
        fmt.styles.insert(
            53,
            crate::doc::sprm::DocStyleEntry {
                istd: 53,
                sti: 0x0FFE,
                based_on: Some(0),
                is_para: true,
                name: "正文首行缩进 2".to_owned(),
                pap: DocParaProps {
                    jc: Some(0), // left
                    first_indent_twips: Some(480),
                    ..Default::default()
                },
                chp: DocCharProps::default(),
            },
        );
        fmt.styles.insert(
            54,
            crate::doc::sprm::DocStyleEntry {
                istd: 54,
                sti: 0x0FFE,
                based_on: Some(53),
                is_para: true,
                name: "DerivedFrom53".to_owned(),
                pap: DocParaProps::default(),
                chp: DocCharProps::default(),
            },
        );

        let mut warnings = WarningCollector::new(8);
        let styles_xml = build_styles_xml(&fmt, &mut warnings).expect("styles xml");
        assert!(styles_xml.contains(r#"w:styleId="2""#));
        assert!(styles_xml.contains(r#"w:styleId="DocStyle53""#));
        assert!(styles_xml.contains(r#"<w:basedOn w:val="DocStyle53"/>"#));

        let style_ids = super::build_style_id_map(&fmt.styles);
        let mut p_out = String::new();
        let pp = DocParaProps {
            istd: 53,
            ..Default::default()
        };
        write_ppr_xml(&pp, &style_ids, None, None, &mut p_out);
        assert_eq!(p_out, r#"<w:pPr><w:pStyle w:val="DocStyle53"/></w:pPr>"#);
    }

    #[test]
    fn write_rpr_xml_emits_highlight_after_sz_and_before_underline() {
        let fib = empty_test_fib();
        let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
        let chp = DocCharProps {
            color_hex: Some("112233".to_owned()),
            size_hp: Some(24),
            highlight: Some("yellow"),
            underline: Some(1),
            ..Default::default()
        };
        let mut rpr_out = String::new();
        super::write_rpr_xml(&chp, &fmt, &mut rpr_out);
        assert_eq!(
            rpr_out,
            r#"<w:rPr><w:color w:val="112233"/><w:sz w:val="24"/><w:szCs w:val="24"/><w:highlight w:val="yellow"/><w:u w:val="single"/></w:rPr>"#
        );
    }

    #[test]
    fn emits_doc_defaults_multi_slot_rfonts_and_dop_settings_xml() {
        use crate::doc::sprm::{DocDefaultFonts, DocDocumentProps};

        let fib = empty_test_fib();
        let mut fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
        fmt.fonts = vec![
            "Times New Roman".to_owned(),
            "宋体".to_owned(),
            "Calibri".to_owned(),
            "Tahoma".to_owned(),
        ];
        fmt.default_fonts = DocDefaultFonts {
            ftc_ascii: Some(0),
            ftc_east_asia: Some(1),
            ftc_h_ansi: Some(2),
            ftc_cs: Some(3),
        };
        let mut warnings = WarningCollector::new(8);
        let styles_xml = build_styles_xml(&fmt, &mut warnings).expect("styles xml");
        assert!(styles_xml.contains(
            r#"<w:docDefaults><w:rPrDefault><w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Calibri" w:eastAsia="宋体" w:cs="Tahoma"/></w:rPr></w:rPrDefault></w:docDefaults>"#
        ));

        let chp = DocCharProps {
            ftc_ascii: Some(0),
            ftc_east_asia: Some(1),
            ..Default::default()
        };
        let mut rpr_out = String::new();
        super::write_rpr_xml(&chp, &fmt, &mut rpr_out);
        assert_eq!(
            rpr_out,
            r#"<w:rPr><w:rFonts w:ascii="Times New Roman" w:hAnsi="Times New Roman" w:eastAsia="宋体"/></w:rPr>"#
        );

        let settings = super::build_settings_xml(DocDocumentProps {
            mirror_margins: true,
            default_tab_stop_twips: Some(420),
            no_tab_hang_ind: true,
            space_for_ul: true,
            balance_sbcs_dbcs: true,
            do_not_leave_backslash_alone: false,
            ul_trail_space: true,
            do_not_expand_shift_return: true,
        });
        assert!(settings.contains("<w:mirrorMargins/>"));
        assert!(settings.contains(r#"<w:defaultTabStop w:val="420"/>"#));
        assert!(settings.contains(
            "<w:compat><w:spaceForUL/><w:balanceSingleByteDoubleByteWidth/><w:ulTrailSpace/><w:doNotExpandShiftReturn/><w:noTabHangInd/></w:compat>"
        ));
    }

    #[test]
    fn write_ppr_xml_emits_ilfo_zero_and_explicit_false_keep_break_flags() {
        let style_ids = BTreeMap::new();
        let pp_clear = DocParaProps {
            keep_next: Some(false),
            keep_lines: Some(false),
            page_break_before: Some(false),
            ilfo: Some(0),
            ilvl: Some(3),
            ..Default::default()
        };
        let mut out_clear = String::new();
        write_ppr_xml(&pp_clear, &style_ids, None, None, &mut out_clear);
        assert_eq!(
            out_clear,
            r#"<w:pPr><w:keepNext w:val="0"/><w:keepLines w:val="0"/><w:pageBreakBefore w:val="0"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="0"/></w:numPr></w:pPr>"#
        );

        let pp_set = DocParaProps {
            keep_next: Some(true),
            keep_lines: Some(true),
            page_break_before: Some(true),
            ilfo: Some(2),
            ilvl: Some(3),
            ..Default::default()
        };
        let mut out_set = String::new();
        write_ppr_xml(&pp_set, &style_ids, None, None, &mut out_set);
        assert_eq!(
            out_set,
            r#"<w:pPr><w:keepNext/><w:keepLines/><w:pageBreakBefore/><w:numPr><w:ilvl w:val="3"/><w:numId w:val="2"/></w:numPr></w:pPr>"#
        );

        let mut out_empty = String::new();
        write_ppr_xml(&DocParaProps::default(), &style_ids, None, None, &mut out_empty);
        assert!(out_empty.is_empty());
    }

    #[test]
    fn write_ppr_xml_emits_schema_ordered_frame_pr_numeric_and_symbolic() {
        use crate::doc::sprm::DocFrameProps;

        let style_ids = BTreeMap::new();
        let pp_num = DocParaProps {
            page_break_before: Some(true),
            ilfo: Some(2),
            ilvl: Some(0),
            frame: DocFrameProps {
                width_twips: Some(1744),
                height_abs_raw: Some(0x86C1), // atLeast 1729
                h_space_twips: Some(180),
                v_space_twips: Some(120),
                wrap: Some(2), // around
                pc: Some(0x60), // vert=text (2), horz=margin (1)
                dxa_abs: Some(360),
                dya_abs: Some(1),
                lock_anchor: Some(true),
            },
            ..Default::default()
        };
        let mut out_num = String::new();
        write_ppr_xml(&pp_num, &style_ids, None, None, &mut out_num);
        assert_eq!(
            out_num,
            r#"<w:pPr><w:pageBreakBefore/><w:framePr w:w="1744" w:h="1729" w:hRule="atLeast" w:hSpace="180" w:vSpace="120" w:wrap="around" w:vAnchor="text" w:hAnchor="margin" w:x="360" w:y="1" w:anchorLock="1"/><w:numPr><w:ilvl w:val="0"/><w:numId w:val="2"/></w:numPr></w:pPr>"#
        );

        for (dx, x_attr, dy, y_attr, h_raw, h_attr, pc, v_a, h_a, wrap_v, w_attr, lock, l_attr) in [
            (Some(0), r#"w:xAlign="left""#, Some(-4), r#"w:yAlign="top""#, Some(400), r#"w:h="400" w:hRule="exact""#, Some(0x90), "page", "page", Some(1), "notBeside", Some(false), r#" w:anchorLock="0""#),
            (Some(-4), r#"w:xAlign="center""#, Some(-8), r#"w:yAlign="center""#, Some(0), r#"w:hRule="auto""#, Some(0x00), "margin", "text", Some(3), "none", None, ""),
            (Some(-8), r#"w:xAlign="right""#, Some(-12), r#"w:yAlign="bottom""#, None, "", Some(0x20), "text", "text", Some(4), "tight", None, ""),
            (Some(-12), r#"w:xAlign="inside""#, Some(-16), r#"w:yAlign="inside""#, None, "", None, "text", "text", Some(5), "through", None, ""),
            (Some(-16), r#"w:xAlign="outside""#, Some(-20), r#"w:yAlign="outside""#, None, "", None, "text", "text", Some(0), "auto", None, ""),
        ] {
            let pp = DocParaProps {
                frame: DocFrameProps {
                    width_twips: Some(1200),
                    height_abs_raw: h_raw,
                    h_space_twips: None,
                    v_space_twips: None,
                    wrap: wrap_v,
                    pc,
                    dxa_abs: dx,
                    dya_abs: dy,
                    lock_anchor: lock,
                },
                ..Default::default()
            };
            let mut out = String::new();
            write_ppr_xml(&pp, &style_ids, None, None, &mut out);
            assert!(out.contains(x_attr), "missing {x_attr} in {out}");
            assert!(out.contains(y_attr), "missing {y_attr} in {out}");
            if !h_attr.is_empty() {
                assert!(out.contains(h_attr), "missing {h_attr} in {out}");
            }
            assert!(out.contains(&format!(r#"w:wrap="{w_attr}" w:vAnchor="{v_a}" w:hAnchor="{h_a}""#)));
            if !l_attr.is_empty() {
                assert!(out.contains(l_attr), "missing {l_attr} in {out}");
            }
        }
    }

    #[test]
    fn render_table_group_emits_schema_ordered_layout_and_cell_margins() {
        use crate::doc::sprm::{DocCellMargins, DocTableCellProps};

        let fib = empty_test_fib();
        let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
        let mut warnings = WarningCollector::new(16);

        // Fixed table (default table_autofit=false), gap_half=0 fallback + partial tblCellMar top/left override,
        // and per-cell tcMar between vMerge and vAlign.
        let fixed_paras = vec![
            make_table_para("A", DocParaProps::default(), true),
            make_table_para("B", DocParaProps::default(), true),
            DocParagraph {
                para_props: DocParaProps {
                    in_table: true,
                    is_ttp: true,
                    table_col_edges_twips: vec![0, 1000, 2000],
                    table_col_widths_twips: vec![1000, 1000],
                    table_dxa_gap_half: Some(0),
                    table_cell_margins: DocCellMargins {
                        top: Some(30),
                        left: Some(15),
                        bottom: None,
                        right: None,
                    },
                    table_cell_props: vec![
                        DocTableCellProps {
                            vmerge: Some(false),
                            valign: Some(1),
                            margins: DocCellMargins {
                                top: Some(15),
                                left: Some(20),
                                bottom: Some(0),
                                right: Some(25),
                            },
                        },
                        DocTableCellProps::default(),
                    ],
                    ..DocParaProps::default()
                },
                mark_chp: None,
                ends_cell: false,
                sect_pr: None,
                runs: Vec::new(),
            },
        ];
        let mut out = String::new();
        render_table_group(&fixed_paras, &fmt.styles, &fmt, &mut out, &mut warnings).unwrap();
        assert!(out.contains(
            r#"</w:tblBorders><w:tblLayout w:type="fixed"/><w:tblCellMar><w:top w:w="30" w:type="dxa"/><w:left w:w="15" w:type="dxa"/><w:right w:w="0" w:type="dxa"/></w:tblCellMar></w:tblPr>"#
        ));
        assert!(out.contains(
            r#"<w:vMerge/><w:tcMar><w:top w:w="15" w:type="dxa"/><w:left w:w="20" w:type="dxa"/><w:bottom w:w="0" w:type="dxa"/><w:right w:w="25" w:type="dxa"/></w:tcMar><w:vAlign w:val="center"/></w:tcPr>"#
        ));

        // Autofit enabled omits <w:tblLayout w:type="fixed"/>; negative gap_half does not emit tblCellMar.
        let autofit_paras = vec![
            make_table_para("X", DocParaProps::default(), true),
            DocParagraph {
                para_props: DocParaProps {
                    in_table: true,
                    is_ttp: true,
                    table_col_edges_twips: vec![0, 2000],
                    table_col_widths_twips: vec![2000],
                    table_autofit: true,
                    table_dxa_gap_half: Some(-5),
                    ..DocParaProps::default()
                },
                mark_chp: None,
                ends_cell: false,
                sect_pr: None,
                runs: Vec::new(),
            },
        ];
        let mut autofit_out = String::new();
        render_table_group(
            &autofit_paras,
            &fmt.styles,
            &fmt,
            &mut autofit_out,
            &mut warnings,
        )
        .unwrap();
        assert!(!autofit_out.contains("<w:tblLayout"));
        assert!(!autofit_out.contains("<w:tblCellMar"));
        assert!(!autofit_out.contains("<w:tcMar"));
    }

    #[test]
    fn emits_schema_ordered_bidi_rtl_jc_swaps_and_cs_run_props() {
        use super::{write_ppr_xml_with_bidi, write_rpr_xml, write_sect_pr_xml};
        use crate::doc::sprm::{DocCharProps, DocSectionProps, DocTabStop};

        let style_ids = BTreeMap::new();
        // Physical sprmPJc80=2 (right) + bidi=Some(true) swaps to jc="left"; <w:bidi/> sits between <w:tabs> and <w:spacing>.
        let pp_bidi = DocParaProps {
            tab_stops: vec![DocTabStop {
                pos_twips: 1440,
                jc: 0,
                leader: 0,
            }],
            bidi: Some(true),
            space_after_twips: Some(120),
            jc: Some(2),
            jc_is_logical: false,
            ..Default::default()
        };
        let mut out = String::new();
        write_ppr_xml_with_bidi(&pp_bidi, &style_ids, false, None, None, "", &mut out);
        assert_eq!(
            out,
            r#"<w:pPr><w:tabs><w:tab w:val="left" w:pos="1440"/></w:tabs><w:bidi/><w:spacing w:after="120"/><w:jc w:val="left"/></w:pPr>"#
        );

        // Inherited bidi from style with pp.bidi=None swaps physical jc=0 -> jc="right".
        let pp_inh = DocParaProps {
            jc: Some(0),
            jc_is_logical: false,
            ..Default::default()
        };
        let mut out_inh = String::new();
        write_ppr_xml_with_bidi(&pp_inh, &style_ids, true, None, None, "", &mut out_inh);
        assert_eq!(out_inh, r#"<w:pPr><w:jc w:val="right"/></w:pPr>"#);

        // Explicit pp.bidi=Some(false) overrides inherited bidi; logical sprmPJc is never swapped.
        let pp_override = DocParaProps {
            bidi: Some(false),
            jc: Some(2),
            jc_is_logical: false,
            ..Default::default()
        };
        let mut out_ovr = String::new();
        write_ppr_xml_with_bidi(&pp_override, &style_ids, true, None, None, "", &mut out_ovr);
        assert_eq!(
            out_ovr,
            r#"<w:pPr><w:bidi w:val="0"/><w:jc w:val="right"/></w:pPr>"#
        );

        let pp_logical = DocParaProps {
            bidi: Some(true),
            jc: Some(2),
            jc_is_logical: true,
            ..Default::default()
        };
        let mut out_log = String::new();
        write_ppr_xml_with_bidi(&pp_logical, &style_ids, false, None, None, "", &mut out_log);
        assert_eq!(out_log, r#"<w:pPr><w:bidi/><w:jc w:val="right"/></w:pPr>"#);

        // Table bidiVisual sits between tblpPr and tblW; section bidi sits after cols and before </w:sectPr>.
        let fib = empty_test_fib();
        let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
        let mut warnings = WarningCollector::new(8);
        let tbl_paras = vec![
            make_table_para("RtlCell", DocParaProps::default(), true),
            DocParagraph {
                para_props: DocParaProps {
                    in_table: true,
                    is_ttp: true,
                    table_col_edges_twips: vec![0, 2000],
                    table_col_widths_twips: vec![2000],
                    table_bidi: true,
                    ..DocParaProps::default()
                },
                mark_chp: None,
                ends_cell: false,
                sect_pr: None,
                runs: Vec::new(),
            },
        ];
        let mut tbl_out = String::new();
        render_table_group(&tbl_paras, &fmt.styles, &fmt, &mut tbl_out, &mut warnings).unwrap();
        assert!(tbl_out.starts_with(r#"<w:tbl><w:tblPr><w:bidiVisual/><w:tblW w:w="2000" w:type="dxa"/>"#));

        let sec = DocSectionProps {
            col_count: 2,
            col_space: 360,
            bidi: true,
            ..DocSectionProps::default()
        };
        let mut sec_out = String::new();
        write_sect_pr_xml(&sec, None, None, &mut sec_out);
        assert!(sec_out.ends_with(r#"<w:cols w:num="2" w:space="360"/><w:bidi/></w:sectPr>"#));

        // Run complex-script & RTL formatting: bCs, iCs, szCs override, standalone szCs, and rtl on/off.
        let chp_cs = DocCharProps {
            bold: Some(false),
            bold_cs: Some(true),
            italic: Some(true),
            italic_cs: Some(false),
            size_hp: Some(20),
            size_cs_hp: Some(28),
            rtl: Some(true),
            ..DocCharProps::default()
        };
        let mut rpr_out = String::new();
        write_rpr_xml(&chp_cs, &fmt, &mut rpr_out);
        assert_eq!(
            rpr_out,
            r#"<w:rPr><w:b w:val="0"/><w:bCs/><w:i/><w:iCs w:val="0"/><w:sz w:val="20"/><w:szCs w:val="28"/><w:rtl/></w:rPr>"#
        );

        let chp_cs_only = DocCharProps {
            size_cs_hp: Some(32),
            rtl: Some(false),
            ..DocCharProps::default()
        };
        let mut rpr_only_out = String::new();
        write_rpr_xml(&chp_cs_only, &fmt, &mut rpr_only_out);
        assert_eq!(rpr_only_out, r#"<w:rPr><w:szCs w:val="32"/><w:rtl w:val="0"/></w:rPr>"#);
    }

    #[test]
    fn emits_paragraph_mark_rpr_in_ct_ppr_order_and_skips_empty_chp() {
        use super::{DocFormattingCatalog, DocParagraph, render_paragraph, write_ppr_xml_with_bidi, write_rpr_xml};
        use crate::doc::sprm::{DocCharProps, DocParaProps, DocSectionProps};

        let fib = empty_test_fib();
        let fmt = DocFormattingCatalog::parse(&[], &[], &[], &fib).unwrap();
        let style_ids = BTreeMap::new();

        // 1) write_rpr_xml omits <w:rPr> when only non-emittable fields are present.
        let non_emittable = DocCharProps {
            size_hp: Some(0),
            size_cs_hp: Some(0),
            vert_align: Some(0),
            is_special: true,
            ..DocCharProps::default()
        };
        let mut empty_rpr = String::new();
        write_rpr_xml(&non_emittable, &fmt, &mut empty_rpr);
        assert!(empty_rpr.is_empty(), "non-emittable chp must produce empty rPr, got {empty_rpr}");

        // write_ppr_xml_with_bidi omits <w:pPr> when mark_rpr_xml is empty and no other fields are set.
        let mut empty_ppr = String::new();
        write_ppr_xml_with_bidi(
            &DocParaProps::default(),
            &style_ids,
            false,
            None,
            None,
            &empty_rpr,
            &mut empty_ppr,
        );
        assert!(empty_ppr.is_empty(), "empty pPr+rPr must be omitted, got {empty_ppr}");

        // 2) CT_PPr schema order: <w:jc>/<w:outlineLvl> -> <w:rPr> -> <w:sectPr>.
        let pp_ord = DocParaProps {
            jc: Some(1),
            outline_lvl: Some(2),
            ..DocParaProps::default()
        };
        let sec = DocSectionProps::default();
        let mut ord_out = String::new();
        write_ppr_xml_with_bidi(
            &pp_ord,
            &style_ids,
            false,
            Some(&sec),
            None,
            r#"<w:rPr><w:sz w:val="2"/></w:rPr>"#,
            &mut ord_out,
        );
        assert!(ord_out.starts_with(
            r#"<w:pPr><w:jc w:val="center"/><w:outlineLvl w:val="2"/><w:rPr><w:sz w:val="2"/></w:rPr><w:sectPr>"#
        ));

        // 3) Empty DocParagraph with mark_chp emits <w:p><w:pPr><w:rPr><w:sz w:val="2"/><w:szCs w:val="2"/></w:rPr></w:pPr></w:p>.
        let spacer = DocParagraph {
            para_props: DocParaProps::default(),
            mark_chp: Some(DocCharProps {
                size_hp: Some(2),
                ..DocCharProps::default()
            }),
            ends_cell: false,
            sect_pr: None,
            runs: Vec::new(),
        };
        let mut p_out = String::new();
        let mut warnings = WarningCollector::new(8);
        render_paragraph(&spacer, &style_ids, &fmt, None, &mut p_out, &mut warnings).unwrap();
        assert_eq!(
            p_out,
            r#"<w:p><w:pPr><w:rPr><w:sz w:val="2"/><w:szCs w:val="2"/></w:rPr></w:pPr></w:p>"#
        );
    }
}
