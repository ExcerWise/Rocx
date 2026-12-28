//! PDF metadata, hyperlink annotations, hierarchical outlines, and structure tag tree emission.

use std::collections::{BTreeMap, BTreeSet};
use std::num::NonZeroU16;
use std::ops::Range;

use krilla::action::{Action, LinkAction};
use krilla::annotation::{Annotation, LinkAnnotation, Target};
use krilla::destination::{Destination, XyzDestination};
use krilla::geom::{Point as KrillaPoint, Rect as KrillaRect};
use krilla::metadata::{DateTime, Metadata};
use krilla::outline::{Outline, OutlineNode};
use krilla::page::Page;
use krilla::surface::Surface;
use krilla::tagging::{
    Artifact, ArtifactType, ContentTag, Identifier, Node, SpanTag, TableHeaderScope, Tag, TagGroup,
    TagKind, TagTree,
};
use rocx_contracts::{PartId, ResourceLimits, sanitize_hyperlink_url};
use rocx_fonts::FontKey;
use rocx_layout::{BlockBox, DocumentLayout, ParagraphBox};
use rocx_paint_ir::{
    DisplayCommand, GlyphRunSemantics, PagePdfSemantics, PdfBlockRole, PdfLinkTarget,
    PdfSemanticNode,
};
use rocx_store::{
    OoxmlElement, OoxmlNode, OoxmlPackage, RawXmlElement, RawXmlNode, read_xml_bounded,
};

use crate::error::IoError;
use crate::limits::MAX_PDF_OUTLINE_DEPTH;
use crate::pdf_export::{PdfComplianceProfile, PdfExportOptions};

/// Pre-indexed `(page_index, paragraph_id) -> (x0, y0)` top-left paragraph origins.
pub(crate) type ParagraphOriginIndex = BTreeMap<(usize, u64), (f32, f32)>;

#[derive(Default)]
struct CoreXmlMetadata {
    title: Option<String>,
    author: Option<String>,
    subject: Option<String>,
    description: Option<String>,
    keywords: Option<String>,
    language: Option<String>,
    created: Option<String>,
    modified: Option<String>,
}

/// Builds a fast lookup of every paragraph's top-left origin per page for outline and link jumps.
pub(crate) fn index_paragraph_origins(layout: &DocumentLayout) -> ParagraphOriginIndex {
    let mut index = BTreeMap::new();
    for page in layout.pages.iter() {
        for col in page.columns.iter() {
            collect_block_origins(&col.blocks, page.page_index, 0, &mut index);
        }
        collect_block_origins(&page.footnotes, page.page_index, 0, &mut index);
        collect_block_origins(&page.endnotes, page.page_index, 0, &mut index);
    }
    index
}

fn collect_block_origins(
    blocks: &[BlockBox],
    page_index: usize,
    depth: usize,
    index: &mut ParagraphOriginIndex,
) {
    if depth >= 32 {
        return;
    }
    for block in blocks {
        match block {
            BlockBox::Paragraph(para) => collect_para_origin(para, page_index, depth, index),
            BlockBox::Table(tbl) => {
                for row in tbl.rows.iter() {
                    for cell in row.cells.iter() {
                        collect_block_origins(&cell.blocks, page_index, depth + 1, index);
                    }
                }
            }
            BlockBox::SubDocument(_) => {}
        }
    }
}

fn collect_para_origin(
    para: &ParagraphBox,
    page_index: usize,
    depth: usize,
    index: &mut ParagraphOriginIndex,
) {
    let x = finite_f32_or_zero(para.rect.x0);
    let y = finite_f32_or_zero(para.rect.y0);
    index
        .entry((page_index, para.paragraph_id.0))
        .or_insert((x, y));
    for line in para.lines.iter() {
        for spacer in line.spacers.iter() {
            if let rocx_layout::InlineSpacerKind::InlineDrawing(Some(db)) = &spacer.kind {
                collect_block_origins(&db.textbox_blocks, page_index, depth + 1, index);
            }
        }
    }
}

/// Resolved document metadata paired with the canonical trimmed title and language tag.
pub(crate) struct ResolvedPdfMetadata {
    pub(crate) metadata: Metadata,
    pub(crate) title: Option<String>,
    pub(crate) language: Option<String>,
}

/// Extracts PDF document metadata from `docProps/core.xml` overlaid with `PdfExportOptions`.
pub(crate) fn build_pdf_metadata(
    pkg: &OoxmlPackage,
    pdf_opts: &PdfExportOptions,
    limits: &ResourceLimits,
) -> Result<ResolvedPdfMetadata, IoError> {
    let core = read_core_properties(pkg, limits)?;
    let title = non_empty_str(pdf_opts.title.as_deref(), core.title.as_deref());
    let language = non_empty_str(pdf_opts.language.as_deref(), core.language.as_deref());

    let mut meta = Metadata::new();
    if let Some(ref doc_title) = title {
        meta = meta.title(doc_title.clone());
    }
    if let Some(author) = non_empty_str(pdf_opts.author.as_deref(), core.author.as_deref()) {
        meta = meta.authors(vec![author]);
    }
    if let Some(desc) = non_empty_str(
        pdf_opts.subject.as_deref(),
        core.subject.as_deref().or(core.description.as_deref()),
    ) {
        meta = meta.description(desc);
    }
    if let Some(kw_raw) = non_empty_str(pdf_opts.keywords.as_deref(), core.keywords.as_deref()) {
        let keywords: Vec<String> = kw_raw
            .split([',', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        if !keywords.is_empty() {
            meta = meta.keywords(keywords);
        }
    }
    if let Some(lang) = &language {
        meta = meta.language(lang.clone());
    }
    if pdf_opts.compliance_profile != PdfComplianceProfile::Standard {
        let dt = core
            .modified
            .as_deref()
            .or(core.created.as_deref())
            .and_then(parse_iso_datetime)
            .unwrap_or_else(default_compliance_datetime);
        meta = meta.creation_date(dt);
    }
    Ok(ResolvedPdfMetadata {
        metadata: meta,
        title,
        language,
    })
}

fn default_compliance_datetime() -> DateTime {
    DateTime::new(2026)
        .month(1)
        .day(1)
        .hour(0)
        .minute(0)
        .second(0)
        .utc_offset_hour(0)
}

fn parse_iso_datetime(raw: &str) -> Option<DateTime> {
    let trimmed = raw.trim();
    if trimmed.len() < 10 {
        return None;
    }
    let bytes = trimmed.as_bytes();
    if bytes.get(4) != Some(&b'-') || bytes.get(7) != Some(&b'-') {
        return None;
    }
    let year: u16 = trimmed.get(0..4)?.parse().ok()?;
    let month: u8 = trimmed.get(5..7)?.parse().ok()?;
    let day: u8 = trimmed.get(8..10)?.parse().ok()?;
    let mut dt = DateTime::new(year).month(month).day(day);
    if trimmed.len() >= 19
        && (bytes.get(10) == Some(&b'T') || bytes.get(10) == Some(&b' '))
        && bytes.get(13) == Some(&b':')
        && bytes.get(16) == Some(&b':')
        && let (Ok(hour), Ok(minute), Ok(second)) = (
            trimmed[11..13].parse::<u8>(),
            trimmed[14..16].parse::<u8>(),
            trimmed[17..19].parse::<u8>(),
        )
    {
        dt = dt
            .hour(hour)
            .minute(minute)
            .second(second)
            .utc_offset_hour(0);
    }
    Some(dt)
}

fn non_empty_str(override_val: Option<&str>, fallback: Option<&str>) -> Option<String> {
    override_val
        .or(fallback)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
}

fn read_core_properties(
    pkg: &OoxmlPackage,
    limits: &ResourceLimits,
) -> Result<CoreXmlMetadata, IoError> {
    if let Some(bytes) = find_raw_core_bytes(pkg) {
        let raw_root = read_xml_bounded(bytes, limits)?;
        return Ok(extract_core_from_raw_xml(&raw_root));
    }

    if let Ok(core_id) = PartId::new("docProps/core.xml")
        && let Some(part) = pkg.part(&core_id)
    {
        return Ok(extract_core_from_ooxml_root(&part.root));
    }
    Ok(CoreXmlMetadata::default())
}

fn find_raw_core_bytes(pkg: &OoxmlPackage) -> Option<&[u8]> {
    if let Ok(core_id) = PartId::new("docProps/core.xml")
        && let Some(bytes) = pkg.raw_part(&core_id)
    {
        return Some(bytes);
    }
    pkg.raw_parts()
        .iter()
        .find(|(k, _)| k.as_str().eq_ignore_ascii_case("docProps/core.xml"))
        .map(|(_, v)| v.as_slice())
}

fn extract_core_from_raw_xml(root: &RawXmlElement) -> CoreXmlMetadata {
    let mut out = CoreXmlMetadata::default();
    for node in &root.children {
        let RawXmlNode::Element(elem) = node else {
            continue;
        };
        let mut text = String::new();
        for child in &elem.children {
            if let RawXmlNode::Text(t) = child {
                text.push_str(t.as_ref());
            }
        }
        assign_core_field(&mut out, elem.local_name.as_ref(), &text);
    }
    out
}

fn extract_core_from_ooxml_root(root: &OoxmlElement) -> CoreXmlMetadata {
    let mut out = CoreXmlMetadata::default();
    for node in &root.children {
        let Some(elem) = node.as_element() else {
            continue;
        };
        let mut text = String::new();
        for child in &elem.children {
            if let OoxmlNode::Text(t) = child {
                text.push_str(&t.value);
            }
        }
        assign_core_field(&mut out, elem.local_name.as_ref(), &text);
    }
    out
}

fn assign_core_field(out: &mut CoreXmlMetadata, tag: &str, raw_value: &str) {
    let trimmed = raw_value.trim();
    if trimmed.is_empty() {
        return;
    }
    match tag {
        "title" => out.title = Some(trimmed.to_owned()),
        "creator" => out.author = Some(trimmed.to_owned()),
        "subject" => out.subject = Some(trimmed.to_owned()),
        "description" => out.description = Some(trimmed.to_owned()),
        "keywords" => out.keywords = Some(trimmed.to_owned()),
        "language" => out.language = Some(trimmed.to_owned()),
        "created" => out.created = Some(trimmed.to_owned()),
        "modified" => out.modified = Some(trimmed.to_owned()),
        _ => {}
    }
}

/// Builds a hierarchical PDF outline (`/Outlines`) from `DocumentLayout::toc_entries`.
pub(crate) fn build_pdf_outline(
    layout: &DocumentLayout,
    origins: &ParagraphOriginIndex,
) -> Option<Outline> {
    if layout.toc_entries.is_empty() {
        return None;
    }
    let page_count = layout.pages.len();
    let mut roots: Vec<OutlineNode> = Vec::new();
    let mut stack: Vec<(u8, OutlineNode)> = Vec::new();

    for entry in layout.toc_entries.iter() {
        let title = entry.title.trim();
        if title.is_empty() || entry.page_index >= page_count {
            continue;
        }
        let level = entry.level.clamp(1, MAX_PDF_OUTLINE_DEPTH as u8);
        let (x, y) = origins
            .get(&(entry.page_index, entry.target_paragraph_id.0))
            .copied()
            .unwrap_or((0.0, 0.0));
        let dest = XyzDestination::new(entry.page_index, KrillaPoint::from_xy(x, y));
        let node = OutlineNode::new(title.to_owned(), dest).with_open(true);

        while stack.last().is_some_and(|(top_lvl, _)| *top_lvl >= level) {
            if let Some((_, finished)) = stack.pop() {
                attach_outline_node(finished, &mut stack, &mut roots);
            }
        }
        stack.push((level, node));
    }

    while let Some((_, finished)) = stack.pop() {
        attach_outline_node(finished, &mut stack, &mut roots);
    }

    if roots.is_empty() {
        return None;
    }
    let mut outline = Outline::new();
    for root in roots {
        outline.push_child(root);
    }
    Some(outline)
}

fn attach_outline_node(
    finished: OutlineNode,
    stack: &mut [(u8, OutlineNode)],
    roots: &mut Vec<OutlineNode>,
) {
    if let Some((_, parent)) = stack.last_mut() {
        parent.push_child(finished);
    } else {
        roots.push(finished);
    }
}

/// Link annotation entry paired with its display-list command span and optional tag group.
pub(crate) struct PageLinkSlot {
    pub(crate) cmd_range: Option<Range<usize>>,
    pub(crate) group: Option<TagGroup>,
}

/// Builds a minimal single-entry PDF outline for accessibility validators when no headings exist.
pub(crate) fn build_fallback_ua_outline(title: Option<&str>) -> Outline {
    let label = title
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("Document")
        .to_owned();
    let dest = XyzDestination::new(0, KrillaPoint::from_xy(0.0, 0.0));
    let mut outline = Outline::new();
    outline.push_child(OutlineNode::new(label, dest).with_open(true));
    outline
}

/// Emits external URI and internal `#bookmark` link annotations onto `pdf_page`.
pub(crate) fn emit_page_link_annotations(
    pdf_page: &mut Page<'_>,
    links: &[PdfLinkTarget],
    layout: &DocumentLayout,
    origins: &ParagraphOriginIndex,
    enable_tagging: bool,
    require_annotation_alt: bool,
) -> Vec<PageLinkSlot> {
    let mut slots = Vec::with_capacity(links.len());
    for link in links {
        let Some(rect) = to_krilla_rect(link.rect) else {
            continue;
        };
        let Some(target) = resolve_link_target(link, layout, origins) else {
            continue;
        };
        let annot = if require_annotation_alt {
            Annotation::new_link(
                LinkAnnotation::new(rect, target),
                Some(link_annotation_alt_text(link)),
            )
        } else {
            Annotation::from(LinkAnnotation::new(rect, target))
        };
        let group = if enable_tagging {
            let annot_id = pdf_page.add_tagged_annotation(annot);
            Some(TagGroup::with_children(Tag::Link, vec![annot_id.into()]))
        } else {
            pdf_page.add_annotation(annot);
            None
        };
        slots.push(PageLinkSlot {
            cmd_range: link.cmd_range.clone(),
            group,
        });
    }
    slots
}

fn link_annotation_alt_text(link: &PdfLinkTarget) -> String {
    let raw = link.target.trim();
    if raw.is_empty() {
        "Document link".to_owned()
    } else if link.is_internal_bookmark {
        let name = raw.strip_prefix('#').unwrap_or(raw);
        format!("Link to bookmark {name}")
    } else {
        raw.to_owned()
    }
}

fn resolve_link_target(
    link: &PdfLinkTarget,
    layout: &DocumentLayout,
    origins: &ParagraphOriginIndex,
) -> Option<Target> {
    if link.is_internal_bookmark {
        let name = link
            .target
            .strip_prefix('#')
            .unwrap_or(link.target.as_ref());
        let loc = layout.bookmarks.get(name)?;
        if loc.page_index >= layout.pages.len() {
            return None;
        }
        let (x, y) = origins
            .get(&(loc.page_index, loc.paragraph_id.0))
            .copied()
            .unwrap_or((0.0, 0.0));
        let dest = XyzDestination::new(loc.page_index, KrillaPoint::from_xy(x, y));
        Some(Target::Destination(Destination::Xyz(dest)))
    } else {
        let safe_uri = sanitize_hyperlink_url(link.target.as_ref())?;
        Some(Target::Action(Action::Link(LinkAction::new(safe_uri))))
    }
}

struct ActiveTagScope<'a> {
    node: &'a PdfSemanticNode,
    group: TagGroup,
    next_child_idx: usize,
    active_link_idx: Option<usize>,
    text_order: Vec<(usize, u32)>,
}

/// Manages strict leaf `start_tagged`/`end_tagged` pairing and single-parent `Identifier` ownership.
pub(crate) struct PageTagSession<'a> {
    blocks: &'a [PdfSemanticNode],
    run_texts: &'a BTreeMap<usize, GlyphRunSemantics>,
    run_offsets: &'a BTreeMap<usize, u32>,
    outlined_fonts: Option<&'a BTreeSet<FontKey>>,
    require_heading_title: bool,
    top_idx: usize,
    stack: Vec<ActiveTagScope<'a>>,
    link_slots: Vec<PageLinkSlot>,
    root_groups: Vec<TagGroup>,
    active_content_tag: bool,
}

impl<'a> PageTagSession<'a> {
    #[cfg(test)]
    pub(crate) fn new(semantics: &'a PagePdfSemantics, link_slots: Vec<PageLinkSlot>) -> Self {
        Self {
            blocks: &semantics.blocks,
            run_texts: &semantics.run_texts,
            run_offsets: &semantics.run_offsets,
            outlined_fonts: None,
            require_heading_title: false,
            top_idx: 0,
            stack: Vec::new(),
            link_slots,
            root_groups: Vec::new(),
            active_content_tag: false,
        }
    }

    pub(crate) fn new_with_outlined_fonts(
        semantics: &'a PagePdfSemantics,
        link_slots: Vec<PageLinkSlot>,
        outlined_fonts: &'a BTreeSet<FontKey>,
    ) -> Self {
        Self {
            blocks: &semantics.blocks,
            run_texts: &semantics.run_texts,
            run_offsets: &semantics.run_offsets,
            outlined_fonts: Some(outlined_fonts),
            require_heading_title: false,
            top_idx: 0,
            stack: Vec::new(),
            link_slots,
            root_groups: Vec::new(),
            active_content_tag: false,
        }
    }

    pub(crate) fn with_require_heading_title(mut self, require: bool) -> Self {
        self.require_heading_title = require;
        self
    }

    /// Advances semantic scopes to `cmd_idx` and begins a leaf tag on `surface` if appropriate.
    pub(crate) fn begin_leaf_command(
        &mut self,
        cmd_idx: usize,
        cmd: &DisplayCommand,
        surface: &mut Surface<'_>,
    ) -> bool {
        if !is_leaf_draw_command(cmd) {
            return false;
        }
        self.advance_to_cmd(cmd_idx);

        if self.in_artifact_context() {
            surface.start_tagged(ContentTag::Artifact(Artifact::with_kind(
                ArtifactType::Layout,
            )));
            self.active_content_tag = true;
            return true;
        }

        let tag = if let Some(sem) = self.run_texts.get(&cmd_idx)
            && command_needs_actual_text(cmd, sem, self.outlined_fonts)
        {
            ContentTag::Span(SpanTag::empty().with_actual_text(Some(sem.text.as_ref())))
        } else {
            ContentTag::Other
        };
        let id = surface.start_tagged(tag);
        self.active_content_tag = true;
        self.attach_leaf_identifier(cmd_idx, id);
        true
    }

    /// Ends the active leaf tag on `surface` if one was opened for the current command.
    pub(crate) fn end_leaf_command(&mut self, surface: &mut Surface<'_>) {
        if self.active_content_tag {
            surface.end_tagged();
            self.active_content_tag = false;
        }
    }

    /// Finalizes all open scopes and attaches any unattached link groups cleanly to `tag_tree`.
    #[cfg(test)]
    pub(crate) fn finish_into(self, tag_tree: &mut TagTree) {
        self.finish_into_with_ocr(tag_tree, Vec::new());
    }

    /// Finalizes all open scopes, splices tagged `PdfOcrLayer` groups at their logical block
    /// positions, and pushes resulting groups into `tag_tree`.
    pub(crate) fn finish_into_with_ocr(
        mut self,
        tag_tree: &mut TagTree,
        ocr_groups: Vec<(Option<u64>, TagGroup)>,
    ) {
        while self.stack.pop().is_some_and(|scope| {
            self.finalize_scope(scope);
            true
        }) {}
        for block in &self.blocks[self.top_idx..] {
            if block.start_cmd == block.end_cmd
                && let Some(placeholder) = build_empty_table_placeholder(block)
            {
                self.root_groups.push(placeholder);
            }
        }
        self.top_idx = self.blocks.len();
        self.splice_ocr_groups(ocr_groups);
        for mut slot in self.link_slots {
            if let Some(link_group) = slot.group.take() {
                self.root_groups.push(link_group);
            }
        }
        for group in self.root_groups {
            if !group.children.is_empty() {
                tag_tree.push(group);
            }
        }
    }

    fn splice_ocr_groups(&mut self, ocr_groups: Vec<(Option<u64>, TagGroup)>) {
        if ocr_groups.is_empty() {
            return;
        }
        let mut last_inserted_for: Option<(Option<u64>, usize)> = None;
        for (after_block_id, ocr_group) in ocr_groups {
            let insert_idx = if let Some((prev_anchor, prev_idx)) = last_inserted_for
                && prev_anchor == after_block_id
            {
                (prev_idx + 1).min(self.root_groups.len())
            } else if let Some(target_id) = after_block_id {
                let target_bytes = doc_tag_id(target_id);
                self.root_groups
                    .iter()
                    .rposition(|g| g.tag.id() == Some(&target_bytes))
                    .map_or(self.root_groups.len(), |pos| pos + 1)
            } else {
                0
            };
            self.root_groups.insert(insert_idx, ocr_group);
            last_inserted_for = Some((after_block_id, insert_idx));
        }
    }

    fn advance_to_cmd(&mut self, cmd_idx: usize) {
        while self
            .stack
            .last()
            .is_some_and(|top| cmd_idx >= top.node.end_cmd)
        {
            if let Some(scope) = self.stack.pop() {
                self.finalize_scope(scope);
            }
        }

        loop {
            let next_node = if let Some(parent) = self.stack.last_mut() {
                while parent.next_child_idx < parent.node.children.len()
                    && parent.node.children[parent.next_child_idx].end_cmd <= cmd_idx
                {
                    let skipped = &parent.node.children[parent.next_child_idx];
                    if skipped.start_cmd == skipped.end_cmd
                        && let Some(placeholder) = build_empty_table_placeholder(skipped)
                    {
                        parent.group.push(placeholder);
                    }
                    parent.next_child_idx += 1;
                }
                let child = parent.node.children.get(parent.next_child_idx);
                if let Some(c) = child
                    && c.start_cmd <= cmd_idx
                    && cmd_idx < c.end_cmd
                {
                    parent.next_child_idx += 1;
                    Some(c)
                } else {
                    None
                }
            } else {
                while self.top_idx < self.blocks.len()
                    && self.blocks[self.top_idx].end_cmd <= cmd_idx
                {
                    let skipped = &self.blocks[self.top_idx];
                    if skipped.start_cmd == skipped.end_cmd
                        && let Some(placeholder) = build_empty_table_placeholder(skipped)
                    {
                        self.root_groups.push(placeholder);
                    }
                    self.top_idx += 1;
                }
                let block = self.blocks.get(self.top_idx);
                if let Some(b) = block
                    && b.start_cmd <= cmd_idx
                    && cmd_idx < b.end_cmd
                {
                    self.top_idx += 1;
                    Some(b)
                } else {
                    None
                }
            };

            let Some(node) = next_node else {
                break;
            };
            let heading_title = (self.require_heading_title
                && matches!(node.role, PdfBlockRole::Heading(_)))
            .then(|| extract_heading_title(node, self.run_texts));
            let mut tag = tag_kind_for_node_with_title(node, heading_title);
            if let Some((part, id)) = &node.source {
                // Temporary join key, removed before serializing the tag tree.
                tag.set_id(Some(part.as_str().bytes().chain(id.0.to_be_bytes()).into()));
            }
            self.stack.push(ActiveTagScope {
                node,
                group: TagGroup::new(tag),
                next_child_idx: 0,
                active_link_idx: None,
                text_order: Vec::new(),
            });
        }
    }

    fn in_artifact_context(&self) -> bool {
        if self.stack.is_empty() {
            return true;
        }
        if self
            .stack
            .iter()
            .any(|s| s.node.role == PdfBlockRole::Artifact)
        {
            return true;
        }
        matches!(
            self.stack.last().map(|s| s.node.role),
            Some(PdfBlockRole::Table | PdfBlockRole::TableRow)
        )
    }

    fn attach_leaf_identifier(&mut self, cmd_idx: usize, id: Identifier) {
        let matching_link = self.find_link_for_cmd(cmd_idx);

        let Some(top) = self.stack.last_mut() else {
            let dummy_tag = TagGroup::with_children(Tag::P, vec![id.into()]);
            self.root_groups.push(dummy_tag);
            return;
        };

        if let Some(prev_idx) = top.active_link_idx
            && Some(prev_idx) != matching_link
        {
            if let Some(link_group) = self.link_slots[prev_idx].group.take() {
                top.group.push(link_group);
            }
            top.active_link_idx = None;
        }

        if let Some(link_idx) = matching_link
            && let Some(link_group) = self.link_slots[link_idx].group.as_mut()
        {
            link_group.push(id);
            top.active_link_idx = Some(link_idx);
            return;
        }

        if let Some(&offset) = self.run_offsets.get(&cmd_idx) {
            top.text_order.push((top.group.children.len(), offset));
        }
        top.group.push(id);
    }

    fn find_link_for_cmd(&self, cmd_idx: usize) -> Option<usize> {
        self.link_slots.iter().position(|slot| {
            slot.group.is_some()
                && slot
                    .cmd_range
                    .as_ref()
                    .is_some_and(|r| r.contains(&cmd_idx))
        })
    }

    fn finalize_scope(&mut self, mut scope: ActiveTagScope<'_>) {
        for skipped in &scope.node.children[scope.next_child_idx..] {
            if skipped.start_cmd == skipped.end_cmd
                && let Some(placeholder) = build_empty_table_placeholder(skipped)
            {
                scope.group.push(placeholder);
            }
        }
        if let Some(link_idx) = scope.active_link_idx.take()
            && let Some(link_group) = self.link_slots[link_idx].group.take()
        {
            scope.group.push(link_group);
        }
        if scope.node.role == PdfBlockRole::Artifact || scope.group.children.is_empty() {
            return;
        }
        // The content stream paints bidi runs in visual order. Reorder only
        // text references in /K, keeping decorations and nested groups in place.
        if !scope.text_order.is_sorted_by_key(|&(_, offset)| offset) {
            let children = &mut scope.group.children;
            let mut ordered: Vec<_> = scope
                .text_order
                .iter()
                .map(|&(i, offset)| (offset, children[i].clone()))
                .collect();
            ordered.sort_by_key(|&(offset, _)| offset);
            for ((i, _), (_, child)) in scope.text_order.into_iter().zip(ordered) {
                children[i] = child;
            }
        }
        if let Some(parent) = self.stack.last_mut() {
            parent.group.push(scope.group);
        } else {
            self.root_groups.push(scope.group);
        }
    }
}

/// Layout is paginated, but the structure tree is document-wide. Join adjacent
/// fragments of the same block, including each column of a split row. Krilla
/// writes /MCR references for the children on subsequent pages.
pub(super) fn join_fragments(nodes: &mut Vec<Node>) {
    nodes.dedup_by(|next, prev| {
        if let (Node::Group(next), Node::Group(prev)) = (next, prev)
            && next.tag.id().is_some()
            && next.tag.id() == prev.tag.id()
        {
            prev.children.append(&mut next.children);
            return true;
        }
        false
    });
    for node in nodes.iter_mut() {
        if let Node::Group(group) = node {
            group.tag.set_id(None);
            if matches!(group.tag, TagKind::Table(_)) {
                join_cells(&mut group.children);
            }
            join_fragments(&mut group.children);
        }
    }
    nodes.retain(|node| !matches!(node, Node::Group(group) if group.children.is_empty()));
}

fn doc_tag_id(node_id: u64) -> krilla::tagging::TagId {
    "word/document.xml"
        .bytes()
        .chain(node_id.to_be_bytes())
        .into()
}

fn build_empty_table_placeholder(node: &PdfSemanticNode) -> Option<TagGroup> {
    if node.start_cmd != node.end_cmd {
        return None;
    }
    match node.role {
        PdfBlockRole::TableCell { .. } => {
            let (part, id) = node.source.as_ref()?;
            let mut tag = tag_kind_for_node_with_title(node, None);
            tag.set_id(Some(part.as_str().bytes().chain(id.0.to_be_bytes()).into()));
            Some(TagGroup::new(tag))
        }
        PdfBlockRole::TableRow | PdfBlockRole::Table => {
            let children: Vec<Node> = node
                .children
                .iter()
                .filter_map(build_empty_table_placeholder)
                .map(Node::Group)
                .collect();
            if children.is_empty() {
                return None;
            }
            let mut tag = tag_kind_for_node_with_title(node, None);
            if let Some((part, id)) = &node.source {
                tag.set_id(Some(part.as_str().bytes().chain(id.0.to_be_bytes()).into()));
            }
            Some(TagGroup::with_children(tag, children))
        }
        _ => None,
    }
}

/// A split row may continue multiple cells, and a vertically merged cell
/// can even resume in a different row. Append its children to the first
/// occurrence, before joining paragraph fragments within that cell.
fn join_cells(rows: &mut Vec<Node>) {
    let mut origins = BTreeMap::new();
    for index in 0..rows.len() {
        let (before, current) = rows.split_at_mut(index);
        let Node::Group(row) = &mut current[0] else {
            continue;
        };
        let mut column = 0;
        row.children.retain_mut(|cell| {
            if let Node::Group(group) = cell
                && let Some(id) = group.tag.id()
            {
                let (r, c) = *origins.entry(id.clone()).or_insert((index, column));
                if let Some(Node::Group(prior)) = before.get_mut(r)
                    && let Some(Node::Group(anchor)) = prior.children.get_mut(c)
                {
                    anchor.children.append(&mut group.children);
                    return false;
                }
            }
            column += 1;
            true
        });
    }
    rows.retain(|row| !matches!(row, Node::Group(g) if g.children.is_empty()));
}

fn extract_heading_title(
    node: &PdfSemanticNode,
    run_texts: &BTreeMap<usize, GlyphRunSemantics>,
) -> String {
    let mut raw = String::new();
    for (_, sem) in run_texts.range(node.start_cmd..node.end_cmd) {
        raw.push_str(&sem.text);
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        "Heading".to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
fn tag_kind_for_node(node: &PdfSemanticNode) -> TagKind {
    tag_kind_for_node_with_title(node, None)
}

fn tag_kind_for_node_with_title(node: &PdfSemanticNode, heading_title: Option<String>) -> TagKind {
    match node.role {
        PdfBlockRole::Paragraph | PdfBlockRole::Artifact => Tag::P.into(),
        PdfBlockRole::Heading(level) => {
            let clamped =
                NonZeroU16::new(u16::from(level.clamp(1, 6))).expect("clamped heading level >= 1");
            Tag::Hn(clamped, heading_title).into()
        }
        PdfBlockRole::Table => Tag::Table
            .with_summary(node.alt_text.as_deref().map(ToOwned::to_owned))
            .into(),
        PdfBlockRole::TableRow => Tag::TR.into(),
        PdfBlockRole::TableCell { is_header: true } => Tag::TH(TableHeaderScope::Column).into(),
        PdfBlockRole::TableCell { is_header: false } => Tag::TD.into(),
        PdfBlockRole::Figure => Tag::Figure(node.alt_text.as_deref().map(ToOwned::to_owned)).into(),
        PdfBlockRole::Form => Tag::Form.into(),
    }
}

fn has_special_actual_text_chars(text: &str) -> bool {
    if text.starts_with('\t') {
        return true;
    }
    if !text.trim().is_empty()
        && text.chars().all(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    '(' | ')' | '[' | ']' | '{' | '}' | '«' | '»' | '\u{FD3E}' | '\u{FD3F}'
                )
        })
    {
        return true;
    }
    text.chars().any(|c| {
        matches!(
            c as u32,
            0x00AD
                | 0x200B..=0x200F
                | 0x202A..=0x202E
                | 0x2066..=0x2069
                | 0xE000..=0xF8FF
                | 0xF0000..=0xFFFFD
                | 0x100000..=0x10FFFD
        )
    })
}

fn has_non_monotonic_ranges(ranges: &[Range<usize>]) -> bool {
    let mut prev_end = 0_usize;
    for r in ranges {
        if r.is_empty() || r.start < prev_end {
            return true;
        }
        prev_end = r.end;
    }
    false
}

fn has_multi_char_rtl_glyph(sem: &GlyphRunSemantics) -> bool {
    sem.glyph_byte_ranges.iter().any(|r| {
        sem.text.get(r.clone()).is_some_and(|slice| {
            slice
                .chars()
                .filter(|&c| {
                    matches!(
                        unicode_bidi::bidi_class(c),
                        unicode_bidi::BidiClass::R | unicode_bidi::BidiClass::AL
                    )
                })
                .nth(1)
                .is_some()
        })
    })
}

fn command_needs_actual_text(
    cmd: &DisplayCommand,
    sem: &GlyphRunSemantics,
    outlined_fonts: Option<&BTreeSet<FontKey>>,
) -> bool {
    if sem.text.is_empty() {
        return false;
    }
    match cmd {
        DisplayCommand::DrawGlyphRunVariable(_) => true,
        DisplayCommand::DrawGlyphRunStyled {
            synthesis_flags, ..
        } if *synthesis_flags != 0 => true,
        DisplayCommand::DrawGlyphRun {
            font_key, glyphs, ..
        }
        | DisplayCommand::DrawGlyphRunStyled {
            font_key, glyphs, ..
        } => {
            outlined_fonts.is_some_and(|set| set.contains(&FontKey(*font_key)))
                || glyphs.iter().any(|g| g.glyph_id == 0)
                || !crate::pdf_export::fonts::has_valid_utf8_ranges(sem, glyphs.len())
                || has_non_monotonic_ranges(&sem.glyph_byte_ranges)
                || has_multi_char_rtl_glyph(sem)
                || has_special_actual_text_chars(&sem.text)
        }
        DisplayCommand::StrokeGlyphRun(run) => {
            !run.variations.is_empty()
                || run.synthesis_flags != 0
                || (run.stroke.dash == rocx_paint_ir::StrokeDash::Double
                    && run.stroke.custom_dash.is_none())
                || outlined_fonts.is_some_and(|set| set.contains(&FontKey(run.font_key)))
                || run.glyphs.iter().any(|g| g.glyph_id == 0)
                || !crate::pdf_export::fonts::has_valid_utf8_ranges(sem, run.glyphs.len())
                || has_non_monotonic_ranges(&sem.glyph_byte_ranges)
                || has_multi_char_rtl_glyph(sem)
                || has_special_actual_text_chars(&sem.text)
        }
        DisplayCommand::FillPath { .. }
        | DisplayCommand::FillPathBrush(_)
        | DisplayCommand::StrokePath { .. }
        | DisplayCommand::StrokePathStyled { .. }
        | DisplayCommand::StrokePathBrush(_) => true,
        _ => false,
    }
}

const fn is_leaf_draw_command(cmd: &DisplayCommand) -> bool {
    matches!(
        cmd,
        DisplayCommand::FillRect { .. }
            | DisplayCommand::StrokeRect { .. }
            | DisplayCommand::FillPath { .. }
            | DisplayCommand::FillPathBrush(_)
            | DisplayCommand::StrokePath { .. }
            | DisplayCommand::StrokePathStyled { .. }
            | DisplayCommand::StrokePathBrush(_)
            | DisplayCommand::DrawGlyphRun { .. }
            | DisplayCommand::DrawGlyphRunStyled { .. }
            | DisplayCommand::DrawGlyphRunVariable(_)
            | DisplayCommand::StrokeGlyphRun(_)
            | DisplayCommand::DrawImage { .. }
            | DisplayCommand::SpellSquiggle { .. }
    )
}

fn to_krilla_rect(rect: kurbo::Rect) -> Option<KrillaRect> {
    let norm = rect.abs();
    let x0 = finite_f32(norm.x0)?;
    let y0 = finite_f32(norm.y0)?;
    let x1 = finite_f32(norm.x1)?;
    let y1 = finite_f32(norm.y1)?;
    KrillaRect::from_ltrb(x0, y0, x1, y1)
}

fn finite_f32(value: f64) -> Option<f32> {
    if !value.is_finite() {
        return None;
    }
    let f = value as f32;
    f.is_finite().then_some(f)
}

fn finite_f32_or_zero(value: f64) -> f32 {
    finite_f32(value).unwrap_or(0.0)
}

#[cfg(test)]
mod tests;
