//! Pure-data [`DocumentComplianceSnapshot`] projection built from `OoxmlPackage` and `DocumentLayout`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rocx_contracts::{ComplianceAlignment, ComplianceLineSpacing, NodeId, PartId};
use rocx_layout::{
    BlockBox, LineSpacing, LineSpacingRule, MarkupWalkOptions, PageLayout, ParagraphAlignment,
    ResolvedRunStyle, StyleCascade, UnderlineStyle, VerticalAlign, walk_paragraph_inlines_for_mode,
    walker::InlineToken,
};
use rocx_proof::{
    ComplianceStory, DocumentComplianceSnapshot, MAX_DOCUMENT_COMPLIANCE_PARAGRAPHS,
    OwnedRunFormat, PageNumberFormat, PageNumberLocation, ParagraphComplianceInput,
    ParagraphRunInput, SectionGeometryInput,
};
use rocx_store::{
    NoteKind, OoxmlElement, OoxmlNode, OoxmlPackage, REL_TYPE_FOOTER, REL_TYPE_HEADER, StoryScope,
    settings_part_id, styles_part_id,
};

use super::{
    EditorSession, block_del_context_in_part, build_cascade, resolve_para_with_cascade,
    story_part_and_id,
};

const DEFAULT_PAPER_WIDTH_PT: f32 = 612.0;
const DEFAULT_PAPER_HEIGHT_PT: f32 = 792.0;
const DEFAULT_MARGIN_PT: f32 = 72.0;

#[derive(Default)]
struct LayoutMetrics {
    para_lines: BTreeMap<NodeId, u32>,
    para_first_page: BTreeMap<NodeId, usize>,
    section_first_page: BTreeMap<usize, usize>,
    section_page_count: BTreeMap<usize, usize>,
    section_header_parts: BTreeMap<usize, Vec<PartId>>,
    section_footer_parts: BTreeMap<usize, Vec<PartId>>,
}

struct WalkCtx<'a> {
    session: &'a EditorSession,
    cascade: &'a StyleCascade,
    style_names: &'a BTreeMap<String, String>,
    metrics: &'a LayoutMetrics,
    paragraphs: Vec<ParagraphComplianceInput>,
    table_count: usize,
    table_paragraph_ids: Vec<NodeId>,
}

/// Projects the active document's package XML and computed layout into a pure-data
/// [`DocumentComplianceSnapshot`] suitable for `ProofEngine::check_document_compliance`.
pub(super) fn build_document_compliance_snapshot(
    session: &mut EditorSession,
) -> Result<DocumentComplianceSnapshot, super::CommandError> {
    let layout = session.ensure_layout()?;
    let metrics = collect_layout_metrics(&layout.pages);
    let cascade = build_cascade(session);
    let style_names = collect_style_display_names(session.package());
    let settings_mirror = read_mirror_margins_setting(session.package());

    let mut wctx = WalkCtx {
        session,
        cascade: &cascade,
        style_names: &style_names,
        metrics: &metrics,
        paragraphs: Vec::new(),
        table_count: 0,
        table_paragraph_ids: Vec::new(),
    };

    let sections = walk_body_and_collect_sections(&mut wctx, settings_mirror);
    walk_secondary_stories(&mut wctx);

    let document_language = detect_document_language(session.package());
    Ok(DocumentComplianceSnapshot {
        sections,
        paragraphs: wctx.paragraphs,
        table_count: wctx.table_count,
        table_paragraph_ids: wctx.table_paragraph_ids,
        document_language,
    })
}

fn collect_layout_metrics(pages: &[Arc<PageLayout>]) -> LayoutMetrics {
    let mut metrics = LayoutMetrics::default();
    for page in pages {
        metrics
            .section_first_page
            .entry(page.section_index)
            .or_insert(page.page_index);
        *metrics
            .section_page_count
            .entry(page.section_index)
            .or_insert(0) += 1;

        for hf in page.headers.iter() {
            let list = metrics
                .section_header_parts
                .entry(page.section_index)
                .or_default();
            if !list.contains(&hf.part_id) {
                list.push(hf.part_id.clone());
            }
            record_blocks_metrics(&hf.blocks, page.page_index, &mut metrics);
        }
        for hf in page.footers.iter() {
            let list = metrics
                .section_footer_parts
                .entry(page.section_index)
                .or_default();
            if !list.contains(&hf.part_id) {
                list.push(hf.part_id.clone());
            }
            record_blocks_metrics(&hf.blocks, page.page_index, &mut metrics);
        }
        for col in page.columns.iter() {
            record_blocks_metrics(&col.blocks, page.page_index, &mut metrics);
        }
        record_blocks_metrics(&page.footnotes, page.page_index, &mut metrics);
        record_blocks_metrics(&page.endnotes, page.page_index, &mut metrics);
    }
    metrics
}

fn record_blocks_metrics(blocks: &[BlockBox], page_index: usize, metrics: &mut LayoutMetrics) {
    for block in blocks {
        match block {
            BlockBox::Paragraph(p) => {
                let count = p.lines.len().min(u32::MAX as usize) as u32;
                let entry = metrics.para_lines.entry(p.paragraph_id).or_insert(0);
                *entry = entry.saturating_add(count);
                metrics
                    .para_first_page
                    .entry(p.paragraph_id)
                    .or_insert(page_index);
            }
            BlockBox::Table(t) => {
                for row in t.rows.iter() {
                    for cell in row.cells.iter() {
                        record_blocks_metrics(&cell.blocks, page_index, metrics);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn collect_style_display_names(pkg: &OoxmlPackage) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(styles_id) = styles_part_id(pkg) else {
        return map;
    };
    let Some(part) = pkg.part(&styles_id) else {
        return map;
    };
    for child in &part.root.children {
        let Some(el) = child.as_element().filter(|e| e.is_wml("style")) else {
            continue;
        };
        let Some(style_id) = el.wml_attr("styleId") else {
            continue;
        };
        if let Some(name) = el
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("name")))
            .and_then(|n| n.wml_attr("val"))
        {
            map.insert(style_id.to_owned(), name.to_owned());
        }
    }
    map
}

fn read_mirror_margins_setting(pkg: &OoxmlPackage) -> bool {
    let Some(settings_id) = settings_part_id(pkg) else {
        return false;
    };
    let Some(part) = pkg.part(&settings_id) else {
        return false;
    };
    part.root
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("mirrorMargins")))
        .is_some_and(|el| {
            el.wml_attr("val").is_none_or(|v| {
                !matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "0" | "false" | "off"
                )
            })
        })
}

fn detect_document_language(pkg: &OoxmlPackage) -> Option<String> {
    let styles_id = styles_part_id(pkg)?;
    let part = pkg.part(&styles_id)?;
    let doc_defaults = part
        .root
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("docDefaults")))?;
    let rpr_default = doc_defaults
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPrDefault")))?;
    let rpr = rpr_default
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("rPr")))?;
    let lang = rpr
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("lang")))?;
    lang.wml_attr("val").map(str::to_owned)
}

fn walk_body_and_collect_sections(
    wctx: &mut WalkCtx<'_>,
    settings_mirror: bool,
) -> Vec<SectionGeometryInput> {
    let pkg = wctx.session.package();
    let main_id = pkg.main_part_id().clone();
    let Some(body) = pkg
        .main_part()
        .root
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("body")))
    else {
        return Vec::new();
    };
    let body_clone = body.clone();
    let mut sections = Vec::new();
    let mut current_section_idx = 0usize;
    let mut current_anchor: Option<NodeId> = None;

    for child in &body_clone.children {
        if wctx.paragraphs.len() >= MAX_DOCUMENT_COMPLIANCE_PARAGRAPHS {
            break;
        }
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("p") {
            if current_anchor.is_none() {
                current_anchor = Some(el.id);
            }
            push_paragraph_input(
                wctx,
                &main_id,
                ComplianceStory::Body,
                current_section_idx,
                el,
                false,
                false,
            );
            if let Some(sect_pr) = find_para_sect_pr(el) {
                sections.push(build_section_geometry(
                    wctx.session.package(),
                    wctx.metrics,
                    current_section_idx,
                    current_anchor,
                    sect_pr,
                    settings_mirror,
                ));
                current_section_idx = current_section_idx.saturating_add(1);
                current_anchor = None;
            }
        } else if el.is_wml("tbl") {
            wctx.table_count = wctx.table_count.saturating_add(1);
            let before_len = wctx.paragraphs.len();
            walk_table(
                wctx,
                &main_id,
                ComplianceStory::Body,
                current_section_idx,
                el,
            );
            if let Some(first_tbl_p) = wctx.paragraphs.get(before_len) {
                if current_anchor.is_none() {
                    current_anchor = Some(first_tbl_p.paragraph_id);
                }
                wctx.table_paragraph_ids.push(first_tbl_p.paragraph_id);
            }
        } else if el.is_wml("sdt") {
            walk_sdt_blocks(
                wctx,
                &main_id,
                ComplianceStory::Body,
                current_section_idx,
                el,
                &mut current_anchor,
            );
        } else if el.is_wml("sectPr") {
            sections.push(build_section_geometry(
                wctx.session.package(),
                wctx.metrics,
                current_section_idx,
                current_anchor,
                el,
                settings_mirror,
            ));
            current_section_idx = current_section_idx.saturating_add(1);
            current_anchor = None;
        }
    }

    if sections.is_empty() {
        let mut fallback = SectionGeometryInput {
            section_index: 0,
            anchor_paragraph_id: current_anchor,
            mirror_margins: settings_mirror,
            ..SectionGeometryInput::default()
        };
        populate_section_layout_info(wctx.session.package(), wctx.metrics, &mut fallback);
        sections.push(fallback);
    }
    sections
}

fn find_para_sect_pr(para: &OoxmlElement) -> Option<&OoxmlElement> {
    para.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))?
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("sectPr")))
        .map(|v| &**v)
}

fn walk_table(
    wctx: &mut WalkCtx<'_>,
    part_id: &PartId,
    story: ComplianceStory,
    section_index: usize,
    tbl: &OoxmlElement,
) {
    for child in &tbl.children {
        if wctx.paragraphs.len() >= MAX_DOCUMENT_COMPLIANCE_PARAGRAPHS {
            return;
        }
        let Some(row) = child.as_element().filter(|e| e.is_wml("tr")) else {
            continue;
        };
        let is_header = row
            .children
            .iter()
            .find_map(|c| c.as_element().filter(|e| e.is_wml("trPr")))
            .is_some_and(|trpr| {
                trpr.children
                    .iter()
                    .any(|c| c.as_element().is_some_and(|e| e.is_wml("tblHeader")))
            });
        for rc in &row.children {
            let Some(cell) = rc.as_element().filter(|e| e.is_wml("tc")) else {
                continue;
            };
            for cc in &cell.children {
                if wctx.paragraphs.len() >= MAX_DOCUMENT_COMPLIANCE_PARAGRAPHS {
                    return;
                }
                let Some(el) = cc.as_element() else {
                    continue;
                };
                if el.is_wml("p") {
                    push_paragraph_input(wctx, part_id, story, section_index, el, true, is_header);
                } else if el.is_wml("tbl") {
                    walk_table(wctx, part_id, story, section_index, el);
                }
            }
        }
    }
}

fn walk_sdt_blocks(
    wctx: &mut WalkCtx<'_>,
    part_id: &PartId,
    story: ComplianceStory,
    section_index: usize,
    sdt: &OoxmlElement,
    current_anchor: &mut Option<NodeId>,
) {
    let Some(content) = sdt
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("sdtContent")))
    else {
        return;
    };
    for child in &content.children {
        if wctx.paragraphs.len() >= MAX_DOCUMENT_COMPLIANCE_PARAGRAPHS {
            return;
        }
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("p") {
            if current_anchor.is_none() {
                *current_anchor = Some(el.id);
            }
            push_paragraph_input(wctx, part_id, story, section_index, el, false, false);
        } else if el.is_wml("tbl") {
            wctx.table_count = wctx.table_count.saturating_add(1);
            walk_table(wctx, part_id, story, section_index, el);
        } else if el.is_wml("sdt") {
            walk_sdt_blocks(wctx, part_id, story, section_index, el, current_anchor);
        }
    }
}

fn walk_secondary_stories(wctx: &mut WalkCtx<'_>) {
    let pkg = wctx.session.package();
    let main_id = pkg.main_part_id().clone();
    let mut visited_parts = BTreeSet::new();

    for rel in pkg.relationships().for_owner(Some(&main_id)) {
        let story = if rel.rel_type == REL_TYPE_HEADER {
            ComplianceStory::Header
        } else if rel.rel_type == REL_TYPE_FOOTER {
            ComplianceStory::Footer
        } else {
            continue;
        };
        let scope = StoryScope::HeaderFooter {
            rel_id: rel.id.clone(),
        };
        let Some((pid, part)) = story_part_and_id(pkg, &scope) else {
            continue;
        };
        if !visited_parts.insert(pid.clone()) {
            continue;
        }
        let root_clone = part.root.clone();
        walk_story_root_paragraphs(wctx, &pid, story, &root_clone);
    }

    for (note_kind, story) in [
        (NoteKind::Footnote, ComplianceStory::Footnote),
        (NoteKind::Endnote, ComplianceStory::Endnote),
    ] {
        let scope = StoryScope::NotesPart { note_kind };
        let Some((pid, part)) = story_part_and_id(wctx.session.package(), &scope) else {
            continue;
        };
        let root_clone = part.root.clone();
        for note in &root_clone.children {
            let Some(el) = note.as_element() else {
                continue;
            };
            let note_type = el.wml_attr("type").unwrap_or("");
            if matches!(note_type, "separator" | "continuationSeparator") {
                continue;
            }
            walk_story_root_paragraphs(wctx, &pid, story, el);
        }
    }
}

fn walk_story_root_paragraphs(
    wctx: &mut WalkCtx<'_>,
    part_id: &PartId,
    story: ComplianceStory,
    container: &OoxmlElement,
) {
    for child in &container.children {
        if wctx.paragraphs.len() >= MAX_DOCUMENT_COMPLIANCE_PARAGRAPHS {
            return;
        }
        let Some(el) = child.as_element() else {
            continue;
        };
        if el.is_wml("p") {
            push_paragraph_input(wctx, part_id, story, 0, el, false, false);
        } else if el.is_wml("tbl") {
            walk_table(wctx, part_id, story, 0, el);
        }
    }
}

fn push_paragraph_input(
    wctx: &mut WalkCtx<'_>,
    part_id: &PartId,
    story: ComplianceStory,
    section_index: usize,
    para: &OoxmlElement,
    is_in_table: bool,
    is_table_header_row: bool,
) {
    let para_style = resolve_para_with_cascade(wctx.cascade, para);
    let style_id = para_style.style_id.as_deref().map(str::to_owned);
    let style_name = style_id
        .as_deref()
        .and_then(|id| wctx.style_names.get(id).cloned());
    let Some(part) = wctx.session.package().part(part_id) else {
        return;
    };
    let del_ctx = block_del_context_in_part(
        part,
        para.id,
        wctx.session.markup_mode(),
        wctx.session.markup_filter(),
    );
    let mut no_comments = Vec::new();
    let walked = walk_paragraph_inlines_for_mode(
        wctx.session.package(),
        part_id,
        wctx.cascade,
        &para_style,
        para,
        MarkupWalkOptions {
            mode: wctx.session.markup_mode(),
            filter: wctx.session.markup_filter(),
            catalog: None,
            enclosing_block_rev: None,
            block_allow_del_text: del_ctx.allow_del_text,
        },
        &mut no_comments,
    );

    let mut runs = Vec::new();
    for tok in &walked.tokens {
        match tok {
            InlineToken::Text {
                text,
                style,
                vanish: false,
                ..
            } if !text.is_empty() => {
                runs.push(ParagraphRunInput {
                    text: text.clone(),
                    lang: style.lang.as_deref().map(str::to_owned),
                    no_proof: style.no_proof(),
                    format: Some(owned_format_from_resolved(style)),
                });
            }
            InlineToken::Tab { vanish: false, .. }
            | InlineToken::PositionalTab { vanish: false, .. } => {
                runs.push(ParagraphRunInput {
                    text: " ".to_owned(),
                    lang: None,
                    no_proof: true,
                    format: None,
                });
            }
            _ => {}
        }
    }

    let mut has_equation = false;
    let mut has_image = false;
    let mut instr_texts = Vec::new();
    scan_para_elements(para, &mut has_equation, &mut has_image, &mut instr_texts);
    let citation_tags = extract_citation_tags(&instr_texts);
    let has_citation_field = !citation_tags.is_empty()
        || instr_texts.iter().any(|s| {
            let upper = s.to_ascii_uppercase();
            upper.contains("CITATION")
                || upper.contains("ZOTERO_ITEM")
                || upper.contains("MENDELEY")
        });

    wctx.paragraphs.push(ParagraphComplianceInput {
        paragraph_id: para.id,
        story,
        section_index,
        style_id,
        style_name,
        outline_level: para_style.outline_level.map(|l| l.saturating_add(1)),
        alignment: map_alignment(para_style.alignment),
        indent_left_pt: para_style.indent_left_pt as f32,
        indent_right_pt: para_style.indent_right_pt as f32,
        indent_first_line_pt: para_style.indent_first_line_pt as f32,
        indent_hanging_pt: para_style.indent_hanging_pt as f32,
        line_spacing: map_line_spacing(para_style.line_spacing),
        space_before_pt: para_style.space_before_pt as f32,
        space_after_pt: para_style.space_after_pt as f32,
        laid_out_lines: wctx.metrics.para_lines.get(&para.id).copied().unwrap_or(0),
        page_index: wctx.metrics.para_first_page.get(&para.id).copied(),
        runs,
        has_list_numbering: para_style.num_id.is_some(),
        has_citation_field,
        citation_tags,
        has_equation,
        has_image,
        is_in_table,
        is_table_header_row,
    });
}

fn owned_format_from_resolved(style: &ResolvedRunStyle) -> OwnedRunFormat {
    OwnedRunFormat {
        font_family: style.font_family.as_ref().map(Arc::clone),
        font_size_pt: style.font_size_pt,
        bold: style.is_bold(),
        italic: style.is_italic(),
        underline: style.underline != UnderlineStyle::None,
        all_caps: style.is_caps(),
        small_caps: style.is_small_caps(),
        superscript: style.vertical_align == VerticalAlign::Superscript,
        subscript: style.vertical_align == VerticalAlign::Subscript,
        color_rgb: style.color.map(|c| [c.r, c.g, c.b]),
    }
}

fn map_alignment(align: ParagraphAlignment) -> ComplianceAlignment {
    match align {
        ParagraphAlignment::Center => ComplianceAlignment::Center,
        ParagraphAlignment::Right => ComplianceAlignment::Right,
        ParagraphAlignment::Both
        | ParagraphAlignment::Distribute
        | ParagraphAlignment::LowKashida
        | ParagraphAlignment::MediumKashida
        | ParagraphAlignment::HighKashida
        | ParagraphAlignment::ThaiDistribute => ComplianceAlignment::Justify,
        ParagraphAlignment::Left => ComplianceAlignment::Left,
    }
}

fn map_line_spacing(ls: LineSpacing) -> ComplianceLineSpacing {
    match ls.rule {
        LineSpacingRule::Auto => {
            let hundredths = ((ls.value / 240.0) * 100.0)
                .round()
                .clamp(0.0, f64::from(u16::MAX));
            ComplianceLineSpacing::Multiple {
                hundredths: hundredths as u16,
            }
        }
        LineSpacingRule::Exact => ComplianceLineSpacing::Exact {
            twips: (ls.value * 20.0).round().max(0.0) as u32,
        },
        LineSpacingRule::AtLeast => ComplianceLineSpacing::AtLeast {
            twips: (ls.value * 20.0).round().max(0.0) as u32,
        },
    }
}

fn scan_para_elements(
    elem: &OoxmlElement,
    has_equation: &mut bool,
    has_image: &mut bool,
    instr_texts: &mut Vec<String>,
) {
    if matches!(elem.local_name.as_ref(), "oMath" | "oMathPara") {
        *has_equation = true;
    } else if elem.is_wml("drawing") || elem.is_wml("pict") {
        *has_image = true;
    } else if elem.is_wml("fldSimple")
        && let Some(instr) = elem.wml_attr("instr")
    {
        instr_texts.push(instr.to_owned());
    } else if elem.is_wml("instrText") {
        let mut buf = String::new();
        for ch in &elem.children {
            if let OoxmlNode::Text(t) = ch {
                buf.push_str(&t.value);
            }
        }
        if !buf.trim().is_empty() {
            instr_texts.push(buf);
        }
    }
    for ch in &elem.children {
        if let Some(sub) = ch.as_element() {
            scan_para_elements(sub, has_equation, has_image, instr_texts);
        }
    }
}

fn extract_citation_tags(instr_texts: &[String]) -> Vec<String> {
    let mut tags = Vec::new();
    for raw in instr_texts {
        let trimmed = raw.trim();
        let rest = if trimmed.len() >= 8 && trimmed[..8].eq_ignore_ascii_case("CITATION") {
            trimmed.get(8..).map(str::trim)
        } else {
            None
        };
        if let Some(after) = rest
            && let Some(tag) = after.split_whitespace().next()
            && !tag.is_empty()
            && !tags.iter().any(|t| t == tag)
        {
            tags.push(tag.to_owned());
        }
    }
    tags
}

fn build_section_geometry(
    pkg: &OoxmlPackage,
    metrics: &LayoutMetrics,
    section_index: usize,
    anchor_paragraph_id: Option<NodeId>,
    sect_pr: &OoxmlElement,
    settings_mirror: bool,
) -> SectionGeometryInput {
    let pg_sz = sect_pr
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pgSz")));
    let pg_mar = sect_pr
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pgMar")));
    let pg_num = sect_pr
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pgNumType")));
    let local_mirror = sect_pr
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("mirrorMargins")))
        .map(|el| {
            el.wml_attr("val").is_none_or(|v| {
                !matches!(
                    v.trim().to_ascii_lowercase().as_str(),
                    "0" | "false" | "off"
                )
            })
        });

    let paper_width_pt = pg_sz
        .and_then(|e| e.wml_attr("w"))
        .and_then(parse_twips_to_pt)
        .unwrap_or(DEFAULT_PAPER_WIDTH_PT);
    let paper_height_pt = pg_sz
        .and_then(|e| e.wml_attr("h"))
        .and_then(parse_twips_to_pt)
        .unwrap_or(DEFAULT_PAPER_HEIGHT_PT);
    let margin_top_pt = pg_mar
        .and_then(|e| e.wml_attr("top"))
        .and_then(parse_twips_to_pt)
        .unwrap_or(DEFAULT_MARGIN_PT);
    let margin_bottom_pt = pg_mar
        .and_then(|e| e.wml_attr("bottom"))
        .and_then(parse_twips_to_pt)
        .unwrap_or(DEFAULT_MARGIN_PT);
    let margin_left_pt = pg_mar
        .and_then(|e| e.wml_attr("left"))
        .and_then(parse_twips_to_pt)
        .unwrap_or(DEFAULT_MARGIN_PT);
    let margin_right_pt = pg_mar
        .and_then(|e| e.wml_attr("right"))
        .and_then(parse_twips_to_pt)
        .unwrap_or(DEFAULT_MARGIN_PT);
    let page_number_format =
        pg_num
            .and_then(|e| e.wml_attr("fmt"))
            .and_then(|fmt| match fmt.trim() {
                "decimal" => Some(PageNumberFormat::Decimal),
                "lowerRoman" => Some(PageNumberFormat::LowerRoman),
                _ => None,
            });
    let page_number_start = pg_num
        .and_then(|e| e.wml_attr("start"))
        .and_then(|v| v.trim().parse::<u32>().ok());

    let mut sec = SectionGeometryInput {
        section_index,
        anchor_paragraph_id,
        paper_width_pt,
        paper_height_pt,
        margin_top_pt,
        margin_bottom_pt,
        margin_left_pt,
        margin_right_pt,
        mirror_margins: local_mirror.unwrap_or(settings_mirror),
        first_page_index: 0,
        page_count: 1,
        has_page_number_field: false,
        page_number_location: None,
        page_number_alignment: None,
        page_number_format,
        page_number_start,
    };
    populate_section_layout_info(pkg, metrics, &mut sec);
    sec
}

fn populate_section_layout_info(
    pkg: &OoxmlPackage,
    metrics: &LayoutMetrics,
    sec: &mut SectionGeometryInput,
) {
    if let Some(&first_pg) = metrics.section_first_page.get(&sec.section_index) {
        sec.first_page_index = first_pg;
    }
    if let Some(&pg_cnt) = metrics.section_page_count.get(&sec.section_index) {
        sec.page_count = pg_cnt;
    }
    if let Some(headers) = metrics.section_header_parts.get(&sec.section_index)
        && let Some(align) = find_page_field_alignment(pkg, headers)
    {
        sec.has_page_number_field = true;
        sec.page_number_location = Some(PageNumberLocation::Header);
        sec.page_number_alignment = Some(align);
        return;
    }
    if let Some(footers) = metrics.section_footer_parts.get(&sec.section_index)
        && let Some(align) = find_page_field_alignment(pkg, footers)
    {
        sec.has_page_number_field = true;
        sec.page_number_location = Some(PageNumberLocation::Footer);
        sec.page_number_alignment = Some(align);
    }
}

fn find_page_field_alignment(
    pkg: &OoxmlPackage,
    part_ids: &[PartId],
) -> Option<ComplianceAlignment> {
    for part_id in part_ids {
        let Some(part) = pkg.part(part_id) else {
            continue;
        };
        if let Some(align) = find_page_field_in_elem(&part.root) {
            return Some(align);
        }
    }
    None
}

fn find_page_field_in_elem(elem: &OoxmlElement) -> Option<ComplianceAlignment> {
    if elem.is_wml("p") {
        let mut eq = false;
        let mut img = false;
        let mut instrs = Vec::new();
        scan_para_elements(elem, &mut eq, &mut img, &mut instrs);
        let has_page = instrs.iter().any(|raw| {
            raw.split_whitespace()
                .next()
                .is_some_and(|tok| tok.eq_ignore_ascii_case("PAGE"))
        });
        if has_page {
            return Some(read_para_jc(elem));
        }
    }
    for ch in &elem.children {
        if let Some(sub) = ch.as_element()
            && let Some(align) = find_page_field_in_elem(sub)
        {
            return Some(align);
        }
    }
    None
}

fn read_para_jc(para: &OoxmlElement) -> ComplianceAlignment {
    let val = para
        .children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("pPr")))
        .and_then(|ppr| {
            ppr.children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.is_wml("jc")))
        })
        .and_then(|jc| jc.wml_attr("val"));
    match val {
        Some("center") => ComplianceAlignment::Center,
        Some("right") | Some("end") => ComplianceAlignment::Right,
        Some("both") | Some("distribute") => ComplianceAlignment::Justify,
        _ => ComplianceAlignment::Left,
    }
}

fn parse_twips_to_pt(raw: &str) -> Option<f32> {
    raw.trim().parse::<f32>().ok().map(|tw| tw / 20.0)
}
