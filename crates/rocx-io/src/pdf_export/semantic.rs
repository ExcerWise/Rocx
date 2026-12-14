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
    Artifact, ArtifactType, ContentTag, Identifier, SpanTag, TableHeaderScope, Tag, TagGroup,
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
        dt = dt.hour(hour).minute(minute).second(second).utc_offset_hour(0);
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
}

/// Manages strict leaf `start_tagged`/`end_tagged` pairing and single-parent `Identifier` ownership.
pub(crate) struct PageTagSession<'a> {
    blocks: &'a [PdfSemanticNode],
    run_texts: &'a BTreeMap<usize, GlyphRunSemantics>,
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
    pub(crate) fn finish_into(mut self, tag_tree: &mut TagTree) {
        while self.stack.pop().is_some_and(|scope| {
            self.finalize_scope(scope);
            true
        }) {}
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
            self.stack.push(ActiveTagScope {
                node,
                group: TagGroup::new(tag_kind_for_node_with_title(node, heading_title)),
                next_child_idx: 0,
                active_link_idx: None,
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
        if let Some(link_idx) = scope.active_link_idx.take()
            && let Some(link_group) = self.link_slots[link_idx].group.take()
        {
            scope.group.push(link_group);
        }
        if scope.node.role == PdfBlockRole::Artifact || scope.group.children.is_empty() {
            return;
        }
        if let Some(parent) = self.stack.last_mut() {
            parent.group.push(scope.group);
        } else {
            self.root_groups.push(scope.group);
        }
    }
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
mod tests {
    use std::sync::Arc;

    use krilla::geom::Rect as KrillaRect;
    use krilla::page::PageSettings;
    use krilla::tagging::TagTree;
    use krilla::{Document, SerializeSettings};
    use rocx_contracts::{NodeId, PartId, ResourceLimits};
    use rocx_fonts::{DiscoveryMode, FontRegistry, ShapedTextMeasurer};
    use rocx_layout::{
        BookmarkPageLocation, CollectedTocEntry, LayoutOptions, layout_document_full,
    };
    use rocx_paint_ir::{
        DisplayCommand, PagePdfSemantics, PdfBlockRole, PdfLinkTarget, PdfSemanticNode,
        PositionedGlyph, RasterImageData, Rgba8, StrokeDash, VariableGlyphRun,
    };
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTNOTES,
        CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, OPC_CONTENT_TYPES_NS,
        OPC_RELS_NS, OoxmlPackage, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, REL_TYPE_OFFICE_DOCUMENT,
        REL_TYPE_SETTINGS, REL_TYPE_STYLES, WML_NS, ensure_raw_part, write_zip_deterministic,
    };

    use super::{
        PageTagSession, build_pdf_metadata, build_pdf_outline, emit_page_link_annotations,
        finite_f32, finite_f32_or_zero, index_paragraph_origins, is_leaf_draw_command,
        tag_kind_for_node, to_krilla_rect,
    };
    use crate::pdf_export::PdfExportOptions;

    #[test]
    fn scalar_rect_and_leaf_helpers_handle_boundaries() {
        assert_eq!(finite_f32(12.5), Some(12.5));
        assert_eq!(finite_f32(f64::NAN), None);
        assert_eq!(finite_f32(f64::INFINITY), None);
        assert_eq!(finite_f32(f64::NEG_INFINITY), None);
        assert_eq!(finite_f32(f64::MAX), None);
        assert_eq!(finite_f32_or_zero(f64::MAX), 0.0);
        assert_eq!(finite_f32_or_zero(-3.25), -3.25);

        let normal = to_krilla_rect(kurbo::Rect::new(10.0, 20.0, 50.0, 70.0)).expect("normal rect");
        assert_eq!(
            normal,
            KrillaRect::from_ltrb(10.0, 20.0, 50.0, 70.0).unwrap()
        );

        let inverted =
            to_krilla_rect(kurbo::Rect::new(50.0, 70.0, 10.0, 20.0)).expect("inverted rect");
        assert_eq!(inverted, normal);

        assert!(to_krilla_rect(kurbo::Rect::new(f64::INFINITY, 0.0, 10.0, 10.0)).is_none());
        assert!(to_krilla_rect(kurbo::Rect::new(f64::NAN, 0.0, f64::NAN, 10.0)).is_none());
        assert!(to_krilla_rect(kurbo::Rect::new(10.0, 10.0, 10.0, 20.0)).is_some());

        let rect = kurbo::Rect::new(0.0, 0.0, 10.0, 10.0);
        let img = Arc::new(RasterImageData {
            id: 1,
            width_px: 1,
            height_px: 1,
            rgba8: Arc::from([255_u8, 0, 0, 255]),
        });
        let leaf_cmds = [
            DisplayCommand::FillRect {
                rect,
                color: Rgba8::BLACK,
            },
            DisplayCommand::StrokeRect {
                rect,
                color: Rgba8::BLACK,
                width_pt: 1.0,
            },
            DisplayCommand::FillPath {
                path: kurbo::BezPath::new(),
                color: Rgba8::BLACK,
            },
            DisplayCommand::StrokePath {
                path: kurbo::BezPath::new(),
                color: Rgba8::BLACK,
                width_pt: 1.0,
            },
            DisplayCommand::StrokePathStyled {
                path: kurbo::BezPath::new(),
                color: Rgba8::BLACK,
                width_pt: 1.0,
                dash: StrokeDash::Solid,
            },
            DisplayCommand::DrawGlyphRun {
                font_key: 1,
                size_pt: 12.0,
                color: Rgba8::BLACK,
                glyphs: Vec::<PositionedGlyph>::new(),
            },
            DisplayCommand::DrawGlyphRunStyled {
                font_key: 1,
                size_pt: 12.0,
                color: Rgba8::BLACK,
                synthesis_flags: 0,
                glyphs: Vec::new(),
            },
            DisplayCommand::DrawGlyphRunVariable(Box::new(VariableGlyphRun {
                font_key: 1,
                size_pt: 12.0,
                color: Rgba8::BLACK,
                synthesis_flags: 0,
                variations: Vec::new(),
                glyphs: Vec::new(),
            })),
            DisplayCommand::DrawImage {
                rect,
                image: img,
                opacity: 1.0,
            },
            DisplayCommand::SpellSquiggle {
                start_x: 0.0,
                end_x: 5.0,
                baseline_y: 5.0,
                color: Rgba8::BLACK,
            },
        ];
        for cmd in &leaf_cmds {
            assert!(is_leaf_draw_command(cmd));
        }

        let non_leaf_cmds = [
            DisplayCommand::PushClip(rect),
            DisplayCommand::PopClip,
            DisplayCommand::PushTransform(kurbo::Affine::IDENTITY),
            DisplayCommand::PopTransform,
            DisplayCommand::PushOpacity(0.5),
            DisplayCommand::PopOpacity,
        ];
        for cmd in &non_leaf_cmds {
            assert!(!is_leaf_draw_command(cmd));
        }
    }

    #[test]
    fn build_pdf_metadata_handles_raw_ooxml_case_fallback_and_overrides() {
        let mut blank = OoxmlPackage::new_blank();
        let meta_empty = build_pdf_metadata(
            &blank,
            &PdfExportOptions::default(),
            &ResourceLimits::DEFAULT,
        )
        .expect("empty core");
        assert!(meta_empty.language.is_none());

        let core_xml = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
                               xmlns:dc="http://purl.org/dc/elements/1.1/">
              <dc:title>  Raw Title  </dc:title>
              <dc:creator>Ada Lovelace</dc:creator>
              <dc:subject></dc:subject>
              <dc:description>Desc Fallback</dc:description>
              <cp:keywords>alpha, beta; ; gamma</cp:keywords>
              <dc:language>  en-GB  </dc:language>
              <cp:revision>3</cp:revision>
            </cp:coreProperties>"#;
        ensure_raw_part(
            &mut blank,
            PartId::new("docProps/Core.xml").unwrap(),
            "application/octet-stream",
            core_xml.to_vec(),
        )
        .expect("raw core");

        let meta_raw = build_pdf_metadata(
            &blank,
            &PdfExportOptions::default(),
            &ResourceLimits::DEFAULT,
        )
        .expect("raw core metadata");
        assert_eq!(meta_raw.language.as_deref(), Some("en-GB"));

        let opts_override = PdfExportOptions {
            title: Some("  Override Title ".to_owned()),
            author: Some("   ".to_owned()),
            subject: Some("Override Subject".to_owned()),
            keywords: Some("one; ; two".to_owned()),
            language: Some("de-DE".to_owned()),
            ..PdfExportOptions::default()
        };
        let meta_ovr = build_pdf_metadata(&blank, &opts_override, &ResourceLimits::DEFAULT)
            .expect("override metadata");
        assert_eq!(meta_ovr.language.as_deref(), Some("de-DE"));

        // Exercise parsed OoxmlPart docProps/core.xml extraction path.
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>x</w:t></w:r></w:p><w:sectPr/></w:body></w:document>"#
        );
        let styles_xml = format!(r#"<w:styles xmlns:w="{WML_NS}"/>"#);
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let parsed_core_xml = br#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
            <cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties"
                               xmlns:dc="http://purl.org/dc/elements/1.1/">
              <dc:title>Parsed Title</dc:title>
              <dc:creator>Grace Hopper</dc:creator>
              <dc:subject>Compilers</dc:subject>
              <cp:keywords>cobol, compiler</cp:keywords>
              <dc:language>fr-FR</dc:language>
            </cp:coreProperties>"#;
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/></Types>"#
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
            ("docProps/core.xml".to_owned(), parsed_core_xml.as_slice()),
        ])
        .expect("zip");
        let parsed_pkg = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("parsed pkg")
            .0;
        let meta_parsed = build_pdf_metadata(
            &parsed_pkg,
            &PdfExportOptions::default(),
            &ResourceLimits::DEFAULT,
        )
        .expect("parsed core metadata");
        assert_eq!(meta_parsed.language.as_deref(), Some("fr-FR"));
    }

    fn build_rich_outline_pkg() -> OoxmlPackage {
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}">
              <w:body>
                <w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr>
                  <w:bookmarkStart w:id="0" w:name="bm_top"/><w:r><w:t>Top Heading</w:t></w:r><w:bookmarkEnd w:id="0"/>
                </w:p>
                <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>Sub</w:t></w:r><w:r><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:r><w:t>Endnote ref</w:t></w:r><w:r><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:tbl><w:tr><w:tc><w:p><w:r><w:t>CellPara</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
              </w:body>
            </w:document>"#
        );
        let styles_xml = format!(
            r#"<w:styles xmlns:w="{WML_NS}">
              <w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="24"/></w:rPr></w:style>
              <w:style w:type="paragraph" w:styleId="Heading1"><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="0"/></w:pPr></w:style>
              <w:style w:type="paragraph" w:styleId="Heading2"><w:basedOn w:val="Normal"/><w:pPr><w:outlineLvl w:val="1"/></w:pPr></w:style>
            </w:styles>"#
        );
        let settings_xml = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let footnotes_xml = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:id="1"><w:p><w:r><w:t>Foot body</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let endnotes_xml = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}"><w:endnote w:id="1"><w:p><w:r><w:t>End body</w:t></w:r></w:p></w:endnote></w:endnotes>"#
        );
        let ct = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/><Override PartName="/word/endnotes.xml" ContentType="{CONTENT_TYPE_ENDNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="r1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="r2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="r3" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/><Relationship Id="r4" Type="{REL_TYPE_ENDNOTES}" Target="endnotes.xml"/></Relationships>"#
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
        ])
        .expect("zip");
        OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT)
            .expect("pkg")
            .0
    }

    #[test]
    fn outline_and_origins_cover_edge_cases() {
        let pkg = build_rich_outline_pkg();
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(fonts);
        let mut layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");

        let origins = index_paragraph_origins(&layout);
        assert!(origins.len() >= 5);

        let mut empty_layout = layout.clone();
        empty_layout.toc_entries = Arc::from([]);
        assert!(build_pdf_outline(&empty_layout, &origins).is_none());

        let bm_loc = layout.bookmarks.get("bm_top").expect("bm_top").clone();
        empty_layout.toc_entries = Arc::from([
            CollectedTocEntry {
                level: 1,
                number_prefix: None,
                title: "   ".to_owned(),
                bookmark: None,
                page_index: 0,
                page_number: "1".to_owned(),
                target_paragraph_id: bm_loc.paragraph_id,
                tc_identifier: None,
            },
            CollectedTocEntry {
                level: 2,
                number_prefix: None,
                title: "Offpage".to_owned(),
                bookmark: None,
                page_index: 99,
                page_number: "100".to_owned(),
                target_paragraph_id: bm_loc.paragraph_id,
                tc_identifier: None,
            },
        ]);
        assert!(build_pdf_outline(&empty_layout, &origins).is_none());

        layout.toc_entries = Arc::from([
            CollectedTocEntry {
                level: 0,
                number_prefix: None,
                title: "Zero Clamped".to_owned(),
                bookmark: None,
                page_index: 0,
                page_number: "1".to_owned(),
                target_paragraph_id: bm_loc.paragraph_id,
                tc_identifier: None,
            },
            CollectedTocEntry {
                level: 2,
                number_prefix: None,
                title: "Child L2".to_owned(),
                bookmark: None,
                page_index: 0,
                page_number: "1".to_owned(),
                target_paragraph_id: bm_loc.paragraph_id,
                tc_identifier: None,
            },
            CollectedTocEntry {
                level: 20,
                number_prefix: None,
                title: "Deep Clamped".to_owned(),
                bookmark: None,
                page_index: 0,
                page_number: "1".to_owned(),
                target_paragraph_id: bm_loc.paragraph_id,
                tc_identifier: None,
            },
            CollectedTocEntry {
                level: 1,
                number_prefix: None,
                title: "Sibling L1".to_owned(),
                bookmark: None,
                page_index: 0,
                page_number: "1".to_owned(),
                target_paragraph_id: NodeId(999_999),
                tc_identifier: None,
            },
        ]);
        assert!(build_pdf_outline(&layout, &origins).is_some());
    }

    #[test]
    fn links_and_tag_session_cover_edge_cases() {
        let pkg = build_rich_outline_pkg();
        let fonts = Arc::new(FontRegistry::new(DiscoveryMode::BundledOnly));
        let measurer = ShapedTextMeasurer::new(fonts);
        let mut layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        let origins = index_paragraph_origins(&layout);
        let bm_loc = layout.bookmarks.get("bm_top").expect("bm_top").clone();

        layout.bookmarks.insert(
            "badpage".to_owned(),
            BookmarkPageLocation {
                name: "badpage".to_owned(),
                part_id: PartId::new("word/document.xml").unwrap(),
                paragraph_id: bm_loc.paragraph_id,
                page_index: 42,
                display_page_number: "43".to_owned(),
                end_page_index: 42,
                end_display_page_number: "43".to_owned(),
                outline_level: None,
                text: "x".to_owned(),
            },
        );

        let links = vec![
            PdfLinkTarget {
                rect: kurbo::Rect::new(f64::INFINITY, 0.0, 10.0, 10.0),
                target: Arc::from("https://skip.invalid"),
                is_internal_bookmark: false,
                cmd_range: None,
            },
            PdfLinkTarget {
                rect: kurbo::Rect::new(10.0, 10.0, 50.0, 24.0),
                target: Arc::from("javascript:alert(1)"),
                is_internal_bookmark: false,
                cmd_range: None,
            },
            PdfLinkTarget {
                rect: kurbo::Rect::new(10.0, 10.0, 50.0, 24.0),
                target: Arc::from("#missing_bm"),
                is_internal_bookmark: true,
                cmd_range: None,
            },
            PdfLinkTarget {
                rect: kurbo::Rect::new(10.0, 10.0, 50.0, 24.0),
                target: Arc::from("#badpage"),
                is_internal_bookmark: true,
                cmd_range: None,
            },
            PdfLinkTarget {
                rect: kurbo::Rect::new(10.0, 10.0, 50.0, 24.0),
                target: Arc::from("#bm_top"),
                is_internal_bookmark: true,
                cmd_range: Some(6..7),
            },
            PdfLinkTarget {
                rect: kurbo::Rect::new(10.0, 30.0, 80.0, 44.0),
                target: Arc::from("https://example.org/docs"),
                is_internal_bookmark: false,
                cmd_range: Some(7..8),
            },
            PdfLinkTarget {
                rect: kurbo::Rect::new(10.0, 50.0, 80.0, 64.0),
                target: Arc::from("https://unattached.example.org"),
                is_internal_bookmark: false,
                cmd_range: Some(90..95),
            },
        ];

        let mut krilla_doc = Document::new_with(SerializeSettings {
            enable_tagging: true,
            ..SerializeSettings::default()
        });
        let page_settings = PageSettings::from_wh(612.0, 792.0).expect("page settings");
        let mut p1 = krilla_doc.start_page_with(page_settings.clone());
        let untagged_slots =
            emit_page_link_annotations(&mut p1, &links, &layout, &origins, false, false);
        assert_eq!(untagged_slots.len(), 3);
        assert!(untagged_slots.iter().all(|s| s.group.is_none()));
        p1.finish();

        let sem = sample_semantics_tree();
        let _ = tag_kind_for_node(&sem.blocks[1]);
        let _ = tag_kind_for_node(&sem.blocks[3]);

        let mut p2 = krilla_doc.start_page_with(page_settings);
        let tagged_slots =
            emit_page_link_annotations(&mut p2, &links, &layout, &origins, true, true);
        assert_eq!(tagged_slots.len(), 3);

        let leaf = DisplayCommand::FillRect {
            rect: kurbo::Rect::new(10.0, 10.0, 20.0, 20.0),
            color: Rgba8::BLACK,
        };
        let mut session = PageTagSession::new(&sem, tagged_slots);
        {
            let mut surface = p2.surface();
            assert!(!session.begin_leaf_command(0, &DisplayCommand::PopClip, &mut surface));
            session.end_leaf_command(&mut surface);
            for idx in 0..=9 {
                assert!(session.begin_leaf_command(idx, &leaf, &mut surface));
                session.end_leaf_command(&mut surface);
            }
            surface.finish();
        }
        let mut tag_tree = TagTree::new();
        session.finish_into(&mut tag_tree);
        p2.finish();
        krilla_doc.set_tag_tree(tag_tree);
        let pdf_bytes = krilla_doc.finish().expect("krilla pdf finish");
        assert!(pdf_bytes.starts_with(b"%PDF-"));
    }

    fn sample_semantics_tree() -> PagePdfSemantics {
        PagePdfSemantics {
            blocks: vec![
                PdfSemanticNode {
                    role: PdfBlockRole::Artifact,
                    start_cmd: 1,
                    end_cmd: 2,
                    alt_text: None,
                    children: Vec::new(),
                },
                PdfSemanticNode {
                    role: PdfBlockRole::Heading(0),
                    start_cmd: 2,
                    end_cmd: 3,
                    alt_text: None,
                    children: Vec::new(),
                },
                PdfSemanticNode {
                    role: PdfBlockRole::Table,
                    start_cmd: 3,
                    end_cmd: 9,
                    alt_text: None,
                    children: vec![PdfSemanticNode {
                        role: PdfBlockRole::TableRow,
                        start_cmd: 3,
                        end_cmd: 9,
                        alt_text: None,
                        children: vec![
                            PdfSemanticNode {
                                role: PdfBlockRole::TableCell { is_header: true },
                                start_cmd: 4,
                                end_cmd: 6,
                                alt_text: None,
                                children: vec![PdfSemanticNode {
                                    role: PdfBlockRole::Figure,
                                    start_cmd: 4,
                                    end_cmd: 5,
                                    alt_text: Some(Arc::from("Chart")),
                                    children: Vec::new(),
                                }],
                            },
                            PdfSemanticNode {
                                role: PdfBlockRole::TableCell { is_header: false },
                                start_cmd: 6,
                                end_cmd: 9,
                                alt_text: None,
                                children: vec![PdfSemanticNode {
                                    role: PdfBlockRole::Paragraph,
                                    start_cmd: 6,
                                    end_cmd: 9,
                                    alt_text: None,
                                    children: Vec::new(),
                                }],
                            },
                        ],
                    }],
                },
                PdfSemanticNode {
                    role: PdfBlockRole::Heading(9),
                    start_cmd: 9,
                    end_cmd: 10,
                    alt_text: None,
                    children: Vec::new(),
                },
            ],
            ..PagePdfSemantics::default()
        }
    }

    #[test]
    fn command_needs_actual_text_covers_gid0_synthesis_outlined_and_pua() {
        use std::collections::BTreeSet;
        use std::ops::Range;

        use rocx_fonts::FontKey;
        use rocx_paint_ir::GlyphRunSemantics;

        let make_glyph = |gid: u32| PositionedGlyph {
            glyph_id: gid,
            x: 10.0,
            y: 20.0,
        };
        let make_run_cmd =
            |font_key: u64, gid: u32, synthesis_flags: u8| DisplayCommand::DrawGlyphRunStyled {
                font_key,
                size_pt: 12.0,
                color: Rgba8::BLACK,
                glyphs: vec![make_glyph(gid)],
                synthesis_flags,
            };
        let make_sem = |text: &str, range: Range<usize>| GlyphRunSemantics {
            command_index: 0,
            text: Arc::from(text),
            glyph_byte_ranges: vec![range].into_boxed_slice(),
            paragraph_id: None,
        };

        let normal_cmd = make_run_cmd(7, 42, 0);
        assert!(!super::command_needs_actual_text(
            &normal_cmd,
            &make_sem("A", 0..1),
            None
        ));
        assert!(super::command_needs_actual_text(
            &make_run_cmd(7, 0, 0),
            &make_sem("த", 0..3),
            None
        ));
        assert!(super::command_needs_actual_text(
            &make_run_cmd(7, 42, 1),
            &make_sem("A", 0..1),
            None
        ));
        let outlined: BTreeSet<FontKey> = [FontKey(7)].into_iter().collect();
        assert!(super::command_needs_actual_text(
            &normal_cmd,
            &make_sem("A", 0..1),
            Some(&outlined)
        ));
        assert!(super::command_needs_actual_text(
            &normal_cmd,
            &make_sem("\u{F100}", 0..3),
            None
        ));
        assert!(super::command_needs_actual_text(
            &normal_cmd,
            &make_sem("a\u{00AD}b", 0..4),
            None
        ));
        assert!(super::command_needs_actual_text(
            &normal_cmd,
            &make_sem("A", 0..0),
            None
        ));
    }
}
