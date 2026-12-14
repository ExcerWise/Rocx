//! OOXML story container (`w:body`, `w:tc`, headers/footers, notes, comments) export to ODF.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use rocx_contracts::{ImportWarning, ImportWarningKind, PartId, sanitize_hyperlink_url};
use rocx_fonts::{detect_symbol_encoding, remap_symbol_char};
use rocx_layout::ThemeCatalog;
use rocx_store::{
    CommentSummary, MAX_MCE_DEPTH, MceContext, MceScope, OoxmlElement, OoxmlNode, OoxmlPackage,
    REL_TYPE_COMMENTS, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES, WarningCollector, XmlNamespace,
    list_comments,
};

use crate::limits::MAX_ODT_SPACE_COUNT;
use crate::odt::export::drawings::{DrawingEmitCtx, MediaRegistry, export_vml_pict, export_w_drawing};
use crate::odt::export::lists::{ListStreamEmitter, ListStreamShared, NumberingCatalog};
use crate::odt::export::styles::{
    ExportStyleCatalog, ExportStyleScope, OdfParaStyleSpec, OdfTextStyleSpec, warn_loss,
};
use crate::odt::export::tables::{TableBreakFlags, export_table};
use crate::odt::export::xml::{
    ResolvedRel, attr_any_ns, child_elements, collect_element_text, esc_attr, esc_text,
    find_related_part_id, find_wml_child, resolve_rel_by_id, sanitize_odf_ncname, wml_on_off,
};
use crate::odt::styles::OdtDropCapMode;
use crate::odt::units::count_graphemes;
use crate::{CancellationToken, IoError};

/// Conditional table-style paragraph and run overrides propagated into `<w:tc>` paragraphs.
#[derive(Debug, Clone, Default)]
pub(super) struct CellStyleOverrides {
    pub(super) para: OdfParaStyleSpec,
    pub(super) text: OdfTextStyleSpec,
}

#[derive(Debug, Clone)]
pub(super) struct CommentExportEntry<'a> {
    pub(super) summary: CommentSummary,
    pub(super) odf_name: String,
    pub(super) parent_odf_name: Option<String>,
    pub(super) elem: Option<&'a OoxmlElement>,
}

/// Indexed comments and parent/reply hierarchy built from `word/comments.xml` + `commentsExtended.xml`.
pub(super) struct CommentCatalog<'a> {
    pub(super) by_id: BTreeMap<String, CommentExportEntry<'a>>,
    pub(super) children_by_parent: BTreeMap<String, Vec<String>>,
    pub(super) root_ids: Vec<String>,
    pub(super) comments_part: PartId,
}

impl<'a> CommentCatalog<'a> {
    pub(super) fn from_package(pkg: &'a OoxmlPackage) -> Self {
        let summaries = list_comments(pkg);
        let cmt_part = find_related_part_id(
            pkg,
            Some(pkg.main_part_id()),
            REL_TYPE_COMMENTS,
            Some("word/comments.xml"),
        )
        .or_else(|| PartId::new("word/comments.xml").ok())
        .unwrap_or_else(|| pkg.main_part_id().clone());

        let mut elems_by_id: BTreeMap<String, &'a OoxmlElement> = BTreeMap::new();
        if let Some(part) = pkg.part(&cmt_part) {
            for child in child_elements(&part.root) {
                if child.is_wml("comment")
                    && let Some(id) = child.wml_attr("id")
                {
                    elems_by_id.insert(id.to_owned(), child);
                }
            }
        }

        let mut name_map: BTreeMap<String, String> = BTreeMap::new();
        let mut used_names = BTreeSet::new();
        for c in &summaries {
            let mut candidate = format!("cmt_{}", sanitize_odf_ncname(&c.id, "c"));
            while !used_names.insert(candidate.clone()) {
                candidate.push('_');
            }
            name_map.insert(c.id.clone(), candidate);
        }

        let mut by_id = BTreeMap::new();
        let mut children_by_parent: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut root_ids = Vec::new();
        for c in summaries {
            let odf_name = name_map
                .get(&c.id)
                .cloned()
                .unwrap_or_else(|| "cmt".to_owned());
            let parent_odf_name = c
                .parent_comment_id
                .as_ref()
                .and_then(|pid| name_map.get(pid).cloned());
            if let Some(pid) = c
                .parent_comment_id
                .as_ref()
                .filter(|pid| name_map.contains_key(*pid))
            {
                children_by_parent
                    .entry(pid.clone())
                    .or_default()
                    .push(c.id.clone());
            } else {
                root_ids.push(c.id.clone());
            }
            let elem = elems_by_id.get(&c.id).copied();
            by_id.insert(
                c.id.clone(),
                CommentExportEntry {
                    summary: c,
                    odf_name,
                    parent_odf_name,
                    elem,
                },
            );
        }

        Self {
            by_id,
            children_by_parent,
            root_ids,
            comments_part: cmt_part,
        }
    }
}

/// Pre-indexed footnote & endnote parts from `word/footnotes.xml` and `word/endnotes.xml`.
pub(super) struct NotesCatalog<'a> {
    pub(super) footnotes_part: PartId,
    pub(super) endnotes_part: PartId,
    pub(super) footnotes: BTreeMap<String, &'a OoxmlElement>,
    pub(super) endnotes: BTreeMap<String, &'a OoxmlElement>,
}

impl<'a> NotesCatalog<'a> {
    pub(super) fn from_package(pkg: &'a OoxmlPackage) -> Self {
        let footnotes_part = find_related_part_id(
            pkg,
            Some(pkg.main_part_id()),
            REL_TYPE_FOOTNOTES,
            Some("word/footnotes.xml"),
        )
        .or_else(|| PartId::new("word/footnotes.xml").ok())
        .unwrap_or_else(|| pkg.main_part_id().clone());
        let endnotes_part = find_related_part_id(
            pkg,
            Some(pkg.main_part_id()),
            REL_TYPE_ENDNOTES,
            Some("word/endnotes.xml"),
        )
        .or_else(|| PartId::new("word/endnotes.xml").ok())
        .unwrap_or_else(|| pkg.main_part_id().clone());

        Self {
            footnotes: index_notes_map(pkg, &footnotes_part, "footnote"),
            endnotes: index_notes_map(pkg, &endnotes_part, "endnote"),
            footnotes_part,
            endnotes_part,
        }
    }
}

fn index_notes_map<'a>(
    pkg: &'a OoxmlPackage,
    part_id: &PartId,
    elem_name: &str,
) -> BTreeMap<String, &'a OoxmlElement> {
    let mut map = BTreeMap::new();
    let Some(part) = pkg.part(part_id) else {
        return map;
    };
    for child in child_elements(&part.root) {
        if !child.is_wml(elem_name) {
            continue;
        }
        let Some(id) = child.wml_attr("id") else {
            continue;
        };
        let note_ty = child.wml_attr("type").unwrap_or("normal");
        if id == "-1" || id == "0" || note_ty != "normal" {
            continue;
        }
        map.insert(id.to_owned(), child);
    }
    map
}

#[derive(Debug, Clone)]
struct ChangedRegionDef {
    xml_id: String,
    kind: ChangeKind,
    author: Option<String>,
    date: Option<String>,
    deleted_xml: String,
}

#[derive(Debug, Clone, Copy)]
enum ChangeKind {
    Insertion,
    Deletion,
    FormatChange,
}

/// Collects `<text:changed-region>` entries during export for `<text:tracked-changes>`.
#[derive(Debug, Default)]
pub(super) struct RevisionCollector {
    regions: Vec<ChangedRegionDef>,
    reusable_ids: BTreeMap<(u8, String, Option<String>, Option<String>), String>,
    ins_seq: u32,
    del_seq: u32,
    fmt_seq: u32,
    next_fn_num: u32,
    next_en_num: u32,
}

impl RevisionCollector {
    pub(super) fn register_insertion(&mut self, elem: &OoxmlElement) -> String {
        let author = elem.wml_attr("author").map(str::to_owned);
        let date = elem.wml_attr("date").map(str::to_owned);
        if let Some(wml_id) = elem.wml_attr("id").filter(|s| !s.is_empty()) {
            let key = (0u8, wml_id.to_owned(), author.clone(), date.clone());
            if let Some(existing) = self.reusable_ids.get(&key) {
                return existing.clone();
            }
            self.ins_seq = self.ins_seq.saturating_add(1);
            let xml_id = format!("ct_ins_{}", self.ins_seq);
            self.reusable_ids.insert(key, xml_id.clone());
            self.regions.push(ChangedRegionDef {
                xml_id: xml_id.clone(),
                kind: ChangeKind::Insertion,
                author,
                date,
                deleted_xml: String::new(),
            });
            return xml_id;
        }
        self.ins_seq = self.ins_seq.saturating_add(1);
        let xml_id = format!("ct_ins_{}", self.ins_seq);
        self.regions.push(ChangedRegionDef {
            xml_id: xml_id.clone(),
            kind: ChangeKind::Insertion,
            author,
            date,
            deleted_xml: String::new(),
        });
        xml_id
    }

    pub(super) fn register_deletion(&mut self, elem: &OoxmlElement, deleted_xml: String) -> String {
        self.del_seq = self.del_seq.saturating_add(1);
        let xml_id = format!("ct_del_{}", self.del_seq);
        self.regions.push(ChangedRegionDef {
            xml_id: xml_id.clone(),
            kind: ChangeKind::Deletion,
            author: elem.wml_attr("author").map(str::to_owned),
            date: elem.wml_attr("date").map(str::to_owned),
            deleted_xml,
        });
        xml_id
    }

    pub(super) fn register_format_change(&mut self, elem: &OoxmlElement) -> String {
        let author = elem.wml_attr("author").map(str::to_owned);
        let date = elem.wml_attr("date").map(str::to_owned);
        if let Some(wml_id) = elem.wml_attr("id").filter(|s| !s.is_empty()) {
            let key = (1u8, wml_id.to_owned(), author.clone(), date.clone());
            if let Some(existing) = self.reusable_ids.get(&key) {
                return existing.clone();
            }
            self.fmt_seq = self.fmt_seq.saturating_add(1);
            let xml_id = format!("ct_fmt_{}", self.fmt_seq);
            self.reusable_ids.insert(key, xml_id.clone());
            self.regions.push(ChangedRegionDef {
                xml_id: xml_id.clone(),
                kind: ChangeKind::FormatChange,
                author,
                date,
                deleted_xml: String::new(),
            });
            return xml_id;
        }
        self.fmt_seq = self.fmt_seq.saturating_add(1);
        let xml_id = format!("ct_fmt_{}", self.fmt_seq);
        self.regions.push(ChangedRegionDef {
            xml_id: xml_id.clone(),
            kind: ChangeKind::FormatChange,
            author,
            date,
            deleted_xml: String::new(),
        });
        xml_id
    }

    /// Writes `<text:tracked-changes>` when `track_revisions` is active or regions exist.
    pub(super) fn write_tracked_changes_xml(
        &self,
        out: &mut String,
        track_revisions: bool,
        warnings: &mut WarningCollector,
    ) -> Result<(), IoError> {
        if !track_revisions && self.regions.is_empty() {
            return Ok(());
        }
        let flag = if track_revisions { "true" } else { "false" };
        let _ = write!(out, r#"<text:tracked-changes text:track-changes="{flag}">"#);
        for reg in &self.regions {
            let esc_id = esc_attr(&reg.xml_id, warnings)?;
            let _ = write!(out, r#"<text:changed-region xml:id="{esc_id}">"#);
            let tag = match reg.kind {
                ChangeKind::Insertion => "text:insertion",
                ChangeKind::Deletion => "text:deletion",
                ChangeKind::FormatChange => "text:format-change",
            };
            let _ = write!(out, "<{tag}><office:change-info>");
            if let Some(author) = reg.author.as_deref().filter(|s| !s.is_empty()) {
                let esc_a = esc_text(author, warnings)?;
                let _ = write!(out, "<dc:creator>{esc_a}</dc:creator>");
            }
            if let Some(date) = reg.date.as_deref().filter(|s| !s.is_empty()) {
                let esc_d = esc_text(date, warnings)?;
                let _ = write!(out, "<dc:date>{esc_d}</dc:date>");
            }
            out.push_str("</office:change-info>");
            if matches!(reg.kind, ChangeKind::Deletion) {
                if reg.deleted_xml.is_empty() {
                    out.push_str("<text:p/>");
                } else {
                    out.push_str(&reg.deleted_xml);
                }
            }
            let _ = write!(out, "</{tag}></text:changed-region>");
        }
        out.push_str("</text:tracked-changes>");
        Ok(())
    }
}

/// Shared export context passed recursively across sections, blocks, tables, and notes.
pub(super) struct StoryCtx<'a> {
    pub(super) pkg: &'a OoxmlPackage,
    pub(super) owner_part: PartId,
    pub(super) mce_scope: MceScope,
    pub(super) styles: &'a mut ExportStyleCatalog,
    pub(super) numbering: &'a mut NumberingCatalog,
    pub(super) media: &'a mut MediaRegistry,
    pub(super) list_shared: &'a mut ListStreamShared,
    pub(super) comments: &'a CommentCatalog<'a>,
    pub(super) notes: &'a NotesCatalog<'a>,
    pub(super) revisions: &'a mut RevisionCollector,
    pub(super) emitted_comments: BTreeSet<String>,
    pub(super) emitted_comment_ends: BTreeSet<String>,
    pub(super) unanchored_root_comments: Vec<String>,
    pub(super) bookmarks_by_id: BTreeMap<String, String>,
    pub(super) pending_master_page: Option<String>,
    pub(super) pending_page_number: Option<u32>,
    pub(super) cell_overrides: Option<CellStyleOverrides>,
    pub(super) para_text_spec: OdfTextStyleSpec,
    pub(super) table_depth: usize,
    pub(super) table_seq: u32,
    pub(super) note_depth: usize,
    pub(super) cancel: &'a CancellationToken,
    pub(super) warnings: &'a mut WarningCollector,
}

impl StoryCtx<'_> {
    /// Collects unanchored root comment IDs missing from the main document body so none are dropped.
    pub(super) fn prepare_unanchored_comments(&mut self, body: &OoxmlElement) {
        let mut anchored = BTreeSet::new();
        collect_comment_marker_ids(body, &mut anchored);
        for note in self
            .notes
            .footnotes
            .values()
            .chain(self.notes.endnotes.values())
        {
            collect_comment_marker_ids(note, &mut anchored);
        }
        for root_id in &self.comments.root_ids {
            if !anchored.contains(root_id) && !self.emitted_comments.contains(root_id) {
                self.unanchored_root_comments.push(root_id.clone());
            }
        }
    }

    pub(super) fn take_pending_section_attrs(&mut self) -> (Option<String>, Option<u32>) {
        (
            self.pending_master_page.take(),
            self.pending_page_number.take(),
        )
    }
}

fn collect_comment_marker_ids(root: &OoxmlElement, anchored: &mut BTreeSet<String>) {
    let mut stack = vec![root];
    while let Some(el) = stack.pop() {
        if (el.is_wml("commentRangeStart") || el.is_wml("commentReference"))
            && let Some(id) = el.wml_attr("id")
        {
            anchored.insert(id.to_owned());
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce.as_ref());
            }
        }
    }
}

fn index_bookmarks_in_blocks(blocks: &[(&OoxmlElement, MceScope)]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut stack: Vec<&OoxmlElement> = blocks.iter().map(|(el, _)| *el).collect();
    while let Some(el) = stack.pop() {
        if el.is_wml("bookmarkStart")
            && let Some(id) = el.wml_attr("id")
            && let Some(name) = el.wml_attr("name")
        {
            map.insert(id.to_owned(), name.to_owned());
        }
        for child in el.children.iter().rev() {
            if let OoxmlNode::Element(ce) = child {
                stack.push(ce.as_ref());
            }
        }
    }
    map
}

/// Emits an ordered slice of block-level elements (`w:p`, `w:tbl`, `w:sdt`, `w:ins`, `w:del`, etc.).
pub(super) fn emit_story_block_slice(
    blocks: &[&OoxmlElement],
    out: &mut String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let mce = MceContext::standard();
    let logical_blocks = mce.expand_element_slice(blocks, &ctx.mce_scope, 0, MAX_MCE_DEPTH);
    let prev_bm = std::mem::replace(
        &mut ctx.bookmarks_by_id,
        index_bookmarks_in_blocks(&logical_blocks),
    );
    let mut list_emitter = ListStreamEmitter::new(scope);
    let res = emit_blocks_inner(&logical_blocks, out, scope, &mut list_emitter, ctx);
    list_emitter.close_all(out);
    ctx.bookmarks_by_id = prev_bm;
    res
}

fn is_standalone_page_break_para(el: &OoxmlElement) -> bool {
    if !el.is_wml("p") {
        return false;
    }
    let mut single_run: Option<&OoxmlElement> = None;
    for child in &el.children {
        match child {
            OoxmlNode::Text(t) if t.value.trim().is_empty() => {}
            OoxmlNode::Element(ce) if ce.is_wml("r") && single_run.is_none() => {
                single_run = Some(ce.as_ref());
            }
            _ => return false,
        }
    }
    let Some(run) = single_run else {
        return false;
    };
    let mut has_page_br = false;
    for child in &run.children {
        match child {
            OoxmlNode::Text(t) if t.value.trim().is_empty() => {}
            OoxmlNode::Element(ce)
                if ce.is_wml("br")
                    && !has_page_br
                    && ce.wml_attr("type") == Some("page")
                    && ce.wml_attr("clear").is_none() =>
            {
                has_page_br = true;
            }
            _ => return false,
        }
    }
    has_page_br
}

fn emit_blocks_inner(
    blocks: &[(&OoxmlElement, MceScope)],
    out: &mut String,
    scope: ExportStyleScope,
    list_emitter: &mut ListStreamEmitter,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let mut idx = 0usize;
    let mut pending_tbl_break_before = false;
    while idx < blocks.len() {
        ctx.cancel.check()?;
        let (block, block_scope) = &blocks[idx];
        let block = *block;
        if block.is_wml("p") {
            if idx > 0
                && is_standalone_page_break_para(block)
                && ctx.owner_part.as_str() == "word/document.xml"
                && blocks.get(idx + 1).is_some_and(|(n, _)| n.is_wml("tbl"))
            {
                pending_tbl_break_before = true;
                idx += 1;
                continue;
            }
            let dc_consumed = try_emit_drop_cap_pair(blocks, idx, out, scope, list_emitter, ctx)?;
            if dc_consumed > 0 {
                idx += dc_consumed;
                continue;
            }
            let break_after = !is_standalone_page_break_para(block)
                && ctx.owner_part.as_str() != "word/comments.xml"
                && blocks
                    .get(idx + 1)
                    .is_some_and(|(n, _)| is_standalone_page_break_para(n));
            let prev_mce = std::mem::replace(
                &mut ctx.mce_scope,
                block_scope.push_element(block).into_owned(),
            );
            let res = emit_paragraph_block(block, out, scope, list_emitter, break_after, ctx);
            ctx.mce_scope = prev_mce;
            res?;
            if break_after {
                idx += 1;
            }
        } else if block.is_wml("tbl") {
            list_emitter.close_all(out);
            ensure_section_break_before_table(out, scope, ctx)?;
            let before_page = std::mem::take(&mut pending_tbl_break_before);
            let after_page = ctx.owner_part.as_str() == "word/document.xml"
                && blocks
                    .get(idx + 1)
                    .is_some_and(|(n, _)| is_standalone_page_break_para(n));
            let prev_mce = std::mem::replace(&mut ctx.mce_scope, block_scope.clone());
            let res = export_table(
                block,
                out,
                scope,
                TableBreakFlags {
                    before_page,
                    after_page,
                },
                ctx,
            );
            ctx.mce_scope = prev_mce;
            res?;
            if after_page {
                idx += 1;
            }
        } else if block.is_wml("sdt") {
            if let Some(content) = find_wml_child(block, "sdtContent") {
                let sdt_scope = block_scope.push_element(block);
                let content_scope = sdt_scope.push_element(content);
                let mce = MceContext::standard();
                let logical = mce.logical_children(
                    &content.children,
                    content_scope.as_ref(),
                    0,
                    MAX_MCE_DEPTH,
                );
                let inner: Vec<(&OoxmlElement, MceScope)> = logical
                    .iter(content_scope.as_ref())
                    .filter_map(|item| {
                        item.node
                            .as_element()
                            .map(|el| (el.as_ref(), item.scope.clone()))
                    })
                    .collect();
                emit_blocks_inner(&inner, out, scope, list_emitter, ctx)?;
            }
        } else if block.is_wml("ins") || block.is_wml("moveTo") {
            let prev_mce = std::mem::replace(
                &mut ctx.mce_scope,
                block_scope.push_element(block).into_owned(),
            );
            let res = emit_block_insertion(block, out, scope, list_emitter, ctx);
            ctx.mce_scope = prev_mce;
            res?;
        } else if block.is_wml("del") || block.is_wml("moveFrom") {
            let prev_mce = std::mem::replace(
                &mut ctx.mce_scope,
                block_scope.push_element(block).into_owned(),
            );
            let res = emit_block_deletion(block, out, scope, list_emitter, ctx);
            ctx.mce_scope = prev_mce;
            res?;
        } else if block.is_wml("bookmarkStart") || block.is_wml("bookmarkEnd") {
            let mut bm = String::new();
            emit_bookmark_elem(block, &mut bm, ctx)?;
            if !bm.is_empty() {
                list_emitter.close_all(out);
                let _ = write!(out, "<text:p>{bm}</text:p>");
            }
        } else if block.namespace == XmlNamespace::Omml {
            let txt = collect_element_text(block);
            if !txt.is_empty() {
                list_emitter.close_all(out);
                ensure_section_break_before_table(out, scope, ctx)?;
                let mut p_xml = String::new();
                write_odf_text_with_ws(&txt, &mut p_xml, ctx.warnings)?;
                let _ = write!(out, "<text:p>{p_xml}</text:p>");
            }
            warn_loss(
                ctx.warnings,
                Some(ctx.owner_part.as_str()),
                "block OMML math expression degraded to plain text in ODT export",
            );
        }
        idx += 1;
    }
    Ok(())
}

fn ensure_section_break_before_table(
    out: &mut String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if ctx.pending_master_page.is_none() && ctx.pending_page_number.is_none() {
        return Ok(());
    }
    let (mp, pg) = ctx.take_pending_section_attrs();
    let mut p_spec = OdfParaStyleSpec {
        page_number: pg,
        ..OdfParaStyleSpec::default()
    };
    let mut inner = String::new();
    p_spec.write_xml(&mut inner, ctx.warnings)?;
    let (auto, _) = ctx.styles.auto_scope_mut(scope);
    let style_name = auto.register(
        "paragraph",
        "P",
        Some("Standard"),
        mp.as_deref(),
        None,
        inner,
    )?;
    p_spec.page_number = None;
    let esc_st = esc_attr(&style_name, ctx.warnings)?;
    let _ = write!(out, r#"<text:p text:style-name="{esc_st}"/>"#);
    Ok(())
}

fn emit_block_insertion(
    block: &OoxmlElement,
    out: &mut String,
    scope: ExportStyleScope,
    list_emitter: &mut ListStreamEmitter,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if block.is_wml("moveTo") {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "tracked block moveTo degraded to insertion in ODT export",
        );
    }
    let cid = ctx.revisions.register_insertion(block);
    let esc_cid = esc_attr(&cid, ctx.warnings)?;
    list_emitter.close_all(out);
    let _ = write!(out, r#"<text:change-start text:change-id="{esc_cid}"/>"#);
    let inner: Vec<(&OoxmlElement, MceScope)> = MceContext::standard()
        .logical_children(&block.children, &ctx.mce_scope, 0, MAX_MCE_DEPTH)
        .iter(&ctx.mce_scope)
        .filter_map(|item| {
            item.node
                .as_element()
                .map(|el| (el.as_ref(), item.scope.clone()))
        })
        .collect();
    emit_blocks_inner(&inner, out, scope, list_emitter, ctx)?;
    list_emitter.close_all(out);
    let _ = write!(out, r#"<text:change-end text:change-id="{esc_cid}"/>"#);
    Ok(())
}

fn emit_block_deletion(
    block: &OoxmlElement,
    out: &mut String,
    scope: ExportStyleScope,
    list_emitter: &mut ListStreamEmitter,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if block.is_wml("moveFrom") {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "tracked block moveFrom degraded to deletion in ODT export",
        );
    }
    let inner: Vec<(&OoxmlElement, MceScope)> = MceContext::standard()
        .logical_children(&block.children, &ctx.mce_scope, 0, MAX_MCE_DEPTH)
        .iter(&ctx.mce_scope)
        .filter_map(|item| {
            item.node
                .as_element()
                .map(|el| (el.as_ref(), item.scope.clone()))
        })
        .collect();
    let mut del_buf = String::new();
    let mut del_emitter = ListStreamEmitter::new(scope);
    emit_blocks_inner(&inner, &mut del_buf, scope, &mut del_emitter, ctx)?;
    del_emitter.close_all(&mut del_buf);
    if del_buf.is_empty() {
        let txt = collect_element_text(block);
        if !txt.is_empty() {
            let mut txt_xml = String::new();
            write_odf_text_with_ws(&txt, &mut txt_xml, ctx.warnings)?;
            let _ = write!(del_buf, "<text:p>{txt_xml}</text:p>");
        }
    }
    let cid = ctx.revisions.register_deletion(block, del_buf);
    let esc_cid = esc_attr(&cid, ctx.warnings)?;
    list_emitter.close_all(out);
    let _ = write!(out, r#"<text:change text:change-id="{esc_cid}"/>"#);
    Ok(())
}

fn try_emit_drop_cap_pair(
    blocks: &[(&OoxmlElement, MceScope)],
    idx: usize,
    out: &mut String,
    scope: ExportStyleScope,
    list_emitter: &mut ListStreamEmitter,
    ctx: &mut StoryCtx<'_>,
) -> Result<usize, IoError> {
    let frame_p = blocks[idx].0;
    let Some(frame_ppr) = find_wml_child(frame_p, "pPr") else {
        return Ok(0);
    };
    let mut frame_spec = OdfParaStyleSpec::from_ppr_elem(frame_ppr, &ctx.styles.theme, true);
    let Some(mut dc) = frame_spec.drop_cap.take() else {
        return Ok(0);
    };
    let frame_text = collect_element_text(frame_p);
    let char_count = count_graphemes(&frame_text);
    if !(1..=10).contains(&char_count) {
        return Ok(0);
    }
    let Some((body_p, body_scope)) = blocks.get(idx + 1).map(|(el, sc)| (*el, sc)) else {
        return Ok(0);
    };
    if !body_p.is_wml("p") || has_drop_cap_or_page_break(body_p) {
        return Ok(0);
    }
    let break_after = ctx.owner_part.as_str() != "word/comments.xml"
        && blocks
            .get(idx + 2)
            .is_some_and(|(n, _)| is_standalone_page_break_para(n));

    dc.char_count = char_count as u8;
    if dc.mode == OdtDropCapMode::InMargin {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "drop cap 'in margin' placement exported as standard drop cap in ODT",
        );
    }
    dc.style_name = register_drop_cap_text_style(frame_p, scope, ctx)?;

    let (pending_mp, pending_pg) = ctx.take_pending_section_attrs();
    let body_ppr = find_wml_child(body_p, "pPr");
    let p_style_id = body_ppr
        .and_then(|pr| find_wml_child(pr, "pStyle"))
        .and_then(|e| e.wml_attr("val"));
    let mut direct_spec = body_ppr
        .map(|pr| OdfParaStyleSpec::from_ppr_elem(pr, &ctx.styles.theme, true))
        .unwrap_or_default();
    direct_spec.drop_cap = Some(dc);
    direct_spec.break_before_page = direct_spec
        .break_before_page
        .or(frame_spec.break_before_page);
    direct_spec.suppress_line_numbers = direct_spec
        .suppress_line_numbers
        .or(frame_spec.suppress_line_numbers);
    direct_spec.suppress_auto_hyphens = direct_spec
        .suppress_auto_hyphens
        .or(frame_spec.suppress_auto_hyphens);

    let para_text_spec = extract_para_text_spec(body_p, body_ppr, &ctx.styles.theme);
    let list_info = resolve_para_list_info(&direct_spec, p_style_id, ctx);
    let outline_level = resolve_para_outline_level(&direct_spec, p_style_id, ctx);
    let list_ref = list_info
        .as_ref()
        .map(|(nid, ilvl, start)| (nid.as_str(), *ilvl, *start));
    let _in_list = list_emitter.enter_paragraph(
        out,
        list_ref,
        ctx.list_shared,
        ctx.numbering,
        ctx.warnings,
    )?;

    let frame_inline = emit_drop_cap_frame_inline(frame_p, ctx)?;
    let prev_pts = std::mem::replace(&mut ctx.para_text_spec, para_text_spec.clone());
    let prev_mce = std::mem::replace(
        &mut ctx.mce_scope,
        body_scope.push_element(body_p).into_owned(),
    );
    let seg_res = emit_para_inline_segments(body_p, scope, ctx);
    ctx.mce_scope = prev_mce;
    ctx.para_text_spec = prev_pts;
    let mut segments = seg_res?;
    if segments.is_empty() {
        segments.push((false, frame_inline));
    } else {
        segments[0].1 = format!("{frame_inline}{}", segments[0].1);
    }

    emit_para_segments_xml(
        &segments,
        &direct_spec,
        ParaEmitMeta {
            p_style_id,
            para_text_spec: &para_text_spec,
            outline_level,
            pending: (pending_mp, pending_pg),
            leading_comments: String::new(),
            ppr_change_id: None,
            break_after_page: break_after,
        },
        out,
        scope,
        ctx,
    )?;
    Ok(if break_after { 3 } else { 2 })
}

struct ParaEmitMeta<'a> {
    p_style_id: Option<&'a str>,
    para_text_spec: &'a OdfTextStyleSpec,
    outline_level: Option<u8>,
    pending: (Option<String>, Option<u32>),
    leading_comments: String,
    ppr_change_id: Option<String>,
    break_after_page: bool,
}

fn emit_drop_cap_frame_inline(
    frame_p: &OoxmlElement,
    ctx: &mut StoryCtx<'_>,
) -> Result<String, IoError> {
    let mut out = String::new();
    for ch in child_elements(frame_p) {
        if ch.is_wml("pPr") {
            continue;
        }
        if ch.is_wml("bookmarkStart") || ch.is_wml("bookmarkEnd") {
            emit_bookmark_elem(ch, &mut out, ctx)?;
        } else {
            let txt = collect_element_text(ch);
            if !txt.is_empty() {
                write_odf_text_with_ws(&txt, &mut out, ctx.warnings)?;
            }
        }
    }
    Ok(out)
}

fn has_drop_cap_or_page_break(p: &OoxmlElement) -> bool {
    let Some(ppr) = find_wml_child(p, "pPr") else {
        return false;
    };
    if let Some(frame_pr) = find_wml_child(ppr, "framePr")
        && matches!(frame_pr.wml_attr("dropCap"), Some("drop" | "margin"))
    {
        return true;
    }
    find_wml_child(ppr, "pageBreakBefore").is_some_and(wml_on_off)
}

fn register_drop_cap_text_style(
    frame_p: &OoxmlElement,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<Option<String>, IoError> {
    let Some(first_run) = child_elements(frame_p).find(|e| e.is_wml("r")) else {
        return Ok(None);
    };
    let Some(rpr) = find_wml_child(first_run, "rPr") else {
        return Ok(None);
    };
    let t_spec = OdfTextStyleSpec::from_rpr_elem(rpr, &ctx.styles.theme);
    if t_spec.is_empty() {
        return Ok(None);
    }
    let mut inner = String::new();
    let (auto, fonts) = ctx.styles.auto_scope_mut(scope);
    t_spec.write_xml(&mut inner, fonts, ctx.warnings)?;
    if inner.is_empty() {
        return Ok(None);
    }
    let name = auto.register("text", "T", None, None, None, inner)?;
    Ok(Some(name))
}

fn emit_para_segments_xml(
    segments: &[(bool, String)],
    direct_spec: &OdfParaStyleSpec,
    meta: ParaEmitMeta<'_>,
    out: &mut String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if let Some(cid) = &meta.ppr_change_id {
        let esc_cid = esc_attr(cid, ctx.warnings)?;
        let _ = write!(out, r#"<text:change-start text:change-id="{esc_cid}"/>"#);
    }

    let (mut first_seg_mp, mut first_seg_pg) = meta.pending;
    let seg_count = segments.len();
    for (seg_idx, (has_page_break_before, inline_xml)) in segments.iter().enumerate() {
        let mut spec = build_effective_para_spec(direct_spec, meta.p_style_id, ctx);
        if *has_page_break_before {
            spec.break_before_page = Some(true);
        }
        if meta.break_after_page && seg_idx + 1 == seg_count {
            spec.break_after_page = Some(true);
        }
        if let Some(pnum) = first_seg_pg.take() {
            spec.page_number = Some(pnum);
        }
        let mp_for_seg = first_seg_mp.take();
        let parent_odf = meta
            .p_style_id
            .map(|id| ctx.styles.odf_para_style_name(id).to_owned());

        let style_name = register_para_auto_style(
            &spec,
            meta.para_text_spec,
            parent_odf.as_deref(),
            mp_for_seg.as_deref(),
            scope,
            ctx,
        )?;
        let style_attr = match style_name.as_deref() {
            Some(sname) => {
                let esc = esc_attr(sname, ctx.warnings)?;
                format!(r#" text:style-name="{esc}""#)
            }
            None => String::new(),
        };
        let (open_tag, close_tag) = if let Some(lvl) = meta.outline_level.filter(|_| seg_idx == 0) {
            (
                format!(r#"<text:h{style_attr} text:outline-level="{lvl}">"#),
                "</text:h>",
            )
        } else {
            (format!("<text:p{style_attr}>"), "</text:p>")
        };
        out.push_str(&open_tag);
        if seg_idx == 0 {
            out.push_str(&meta.leading_comments);
        }
        out.push_str(inline_xml);
        out.push_str(close_tag);
    }

    if let Some(cid) = meta.ppr_change_id {
        let esc_cid = esc_attr(&cid, ctx.warnings)?;
        let _ = write!(out, r#"<text:change-end text:change-id="{esc_cid}"/>"#);
    }
    Ok(())
}

fn emit_paragraph_block(
    p: &OoxmlElement,
    out: &mut String,
    scope: ExportStyleScope,
    list_emitter: &mut ListStreamEmitter,
    break_after_page: bool,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let (pending_mp, pending_pg) = ctx.take_pending_section_attrs();
    let ppr = find_wml_child(p, "pPr");
    let p_style_id = ppr
        .and_then(|pr| find_wml_child(pr, "pStyle"))
        .and_then(|e| e.wml_attr("val"));

    let mut direct_spec = ppr
        .map(|pr| OdfParaStyleSpec::from_ppr_elem(pr, &ctx.styles.theme, true))
        .unwrap_or_default();
    if let Some(dc) = &mut direct_spec.drop_cap {
        let g = count_graphemes(&collect_element_text(p));
        if (1..=10).contains(&g) {
            dc.char_count = g as u8;
        }
        if dc.mode == OdtDropCapMode::InMargin {
            warn_loss(
                ctx.warnings,
                Some(ctx.owner_part.as_str()),
                "drop cap 'in margin' placement exported as standard drop cap in ODT",
            );
        }
        dc.style_name = register_drop_cap_text_style(p, scope, ctx)?;
    }

    if let Some(rpr) = ppr.and_then(|pr| find_wml_child(pr, "rPr"))
        && (find_wml_child(rpr, "ins").is_some()
            || find_wml_child(rpr, "del").is_some()
            || find_wml_child(rpr, "moveFrom").is_some()
            || find_wml_child(rpr, "moveTo").is_some())
    {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "tracked paragraph mark insertion/deletion/move omitted in ODT export",
        );
    }

    let ppr_change_id = ppr
        .and_then(|pr| find_wml_child(pr, "pPrChange"))
        .map(|pc| ctx.revisions.register_format_change(pc));

    let para_text_spec = extract_para_text_spec(p, ppr, &ctx.styles.theme);
    let list_info = resolve_para_list_info(&direct_spec, p_style_id, ctx);
    let outline_level = resolve_para_outline_level(&direct_spec, p_style_id, ctx);

    let list_ref = list_info
        .as_ref()
        .map(|(nid, ilvl, start)| (nid.as_str(), *ilvl, *start));
    let _in_list = list_emitter.enter_paragraph(
        out,
        list_ref,
        ctx.list_shared,
        ctx.numbering,
        ctx.warnings,
    )?;

    let prev_pts = std::mem::replace(&mut ctx.para_text_spec, para_text_spec.clone());
    let mut segments = emit_para_inline_segments(p, scope, ctx)?;
    ctx.para_text_spec = prev_pts;
    if segments.is_empty() {
        segments.push((false, String::new()));
    }

    let mut leading_comments = String::new();
    if scope == ExportStyleScope::Content && !ctx.unanchored_root_comments.is_empty() {
        let roots = std::mem::take(&mut ctx.unanchored_root_comments);
        for cid in roots {
            emit_comment_tree(&cid, &mut leading_comments, scope, ctx)?;
        }
    }

    emit_para_segments_xml(
        &segments,
        &direct_spec,
        ParaEmitMeta {
            p_style_id,
            para_text_spec: &para_text_spec,
            outline_level,
            pending: (pending_mp, pending_pg),
            leading_comments,
            ppr_change_id,
            break_after_page,
        },
        out,
        scope,
        ctx,
    )?;
    direct_spec.outline_lvl = None;
    Ok(())
}

fn extract_para_text_spec(
    p: &OoxmlElement,
    ppr: Option<&OoxmlElement>,
    theme: &ThemeCatalog,
) -> OdfTextStyleSpec {
    let Some(rpr) = ppr.and_then(|pr| find_wml_child(pr, "rPr")) else {
        return OdfTextStyleSpec::default();
    };
    let mut spec = OdfTextStyleSpec::from_rpr_elem(rpr, theme);
    if spec.is_empty() {
        return spec;
    }
    filter_spec_by_text_runs(p, &mut spec, theme);
    spec
}

fn filter_spec_by_text_runs(el: &OoxmlElement, spec: &mut OdfTextStyleSpec, theme: &ThemeCatalog) {
    let mut after_note_marker = false;
    for child in child_elements(el) {
        if child.namespace != XmlNamespace::Wml {
            continue;
        }
        match child.local_name.as_ref() {
            "pPr" | "del" | "moveFrom" | "bookmarkStart" | "bookmarkEnd" | "commentRangeStart"
            | "commentRangeEnd" => {}
            "r" => {
                let has_note_marker = child_elements(child)
                    .any(|c| c.is_wml("footnoteRef") || c.is_wml("endnoteRef"));
                if has_note_marker {
                    after_note_marker = true;
                    continue;
                }
                if after_note_marker {
                    after_note_marker = false;
                    if is_synthetic_note_spacer_run(child) {
                        continue;
                    }
                }
                if is_text_bearing_run(child) {
                    let r_spec = find_wml_child(child, "rPr")
                        .map(|pr| OdfTextStyleSpec::from_rpr_elem(pr, theme))
                        .unwrap_or_default();
                    spec.retain_defined_in(&r_spec);
                }
            }
            "sdt" => {
                after_note_marker = false;
                if let Some(content) = find_wml_child(child, "sdtContent") {
                    filter_spec_by_text_runs(content, spec, theme);
                }
            }
            "hyperlink" | "ins" | "moveTo" | "smartTag" | "customXml" | "fldSimple" => {
                after_note_marker = false;
                filter_spec_by_text_runs(child, spec, theme);
            }
            _ => after_note_marker = false,
        }
    }
}

fn is_synthetic_note_spacer_run(run: &OoxmlElement) -> bool {
    if find_wml_child(run, "rPr").is_some() {
        return false;
    }
    let mut non_rpr = child_elements(run).filter(|c| !c.is_wml("rPr"));
    match (non_rpr.next(), non_rpr.next()) {
        (Some(only), None) if only.is_wml("t") => collect_element_text(only) == " ",
        _ => false,
    }
}

fn is_text_bearing_run(run: &OoxmlElement) -> bool {
    child_elements(run).any(|c| {
        c.namespace == XmlNamespace::Wml
            && match c.local_name.as_ref() {
                "t" | "tab" | "cr" | "sym" => true,
                "br" => c.wml_attr("type") != Some("page"),
                _ => false,
            }
    })
}

fn resolve_para_list_info(
    direct: &OdfParaStyleSpec,
    p_style_id: Option<&str>,
    ctx: &mut StoryCtx<'_>,
) -> Option<(String, u8, Option<u32>)> {
    if let Some(nid) = direct.num_id.as_deref() {
        if nid == "0" {
            return None;
        }
        let ilvl = direct.ilvl.unwrap_or(0);
        let start = ctx.numbering.take_start_override(nid, ilvl);
        return Some((nid.to_owned(), ilvl, start));
    }
    if let Some(sid) = p_style_id
        && let Some((nid, ilvl)) = ctx.styles.style_num_link(sid)
    {
        let nid = nid.to_owned();
        let eff_ilvl = direct.ilvl.unwrap_or(ilvl);
        let start = ctx.numbering.take_start_override(&nid, eff_ilvl);
        return Some((nid, eff_ilvl, start));
    }
    None
}

fn resolve_para_outline_level(
    direct: &OdfParaStyleSpec,
    p_style_id: Option<&str>,
    ctx: &StoryCtx<'_>,
) -> Option<u8> {
    if let Some(lvl) = direct.outline_lvl {
        return Some(lvl.saturating_add(1));
    }
    let id = p_style_id?;
    ctx.styles.style_outline_level(id)
}

fn build_effective_para_spec(
    direct: &OdfParaStyleSpec,
    p_style_id: Option<&str>,
    ctx: &StoryCtx<'_>,
) -> OdfParaStyleSpec {
    let mut spec = OdfParaStyleSpec::default();
    if let Some(ov) = &ctx.cell_overrides {
        spec.merge_from(&ov.para);
    }
    let _ = p_style_id;
    spec.merge_from(direct);
    spec
}

fn register_para_auto_style(
    spec: &OdfParaStyleSpec,
    para_text_spec: &OdfTextStyleSpec,
    parent_odf: Option<&str>,
    master_page: Option<&str>,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<Option<String>, IoError> {
    let mut eff_text = para_text_spec.clone();
    if let Some(sup) = spec.suppress_auto_hyphens {
        eff_text.hyphenate.get_or_insert(!sup);
    }
    if spec.is_empty() && eff_text.is_empty() && master_page.is_none() {
        return Ok(parent_odf.map(str::to_owned));
    }
    let mut inner = String::new();
    spec.write_xml(&mut inner, ctx.warnings)?;
    let (auto, fonts) = ctx.styles.auto_scope_mut(scope);
    eff_text.write_xml(&mut inner, fonts, ctx.warnings)?;
    if inner.is_empty() && master_page.is_none() {
        return Ok(parent_odf.map(str::to_owned));
    }
    let name = auto.register("paragraph", "P", parent_odf, master_page, None, inner)?;
    Ok(Some(name))
}

#[derive(Default)]
struct InlineCollector {
    segments: Vec<(bool, String)>,
    current: String,
    pending_page_break: bool,
    trim_one_leading_space: bool,
    field_stack: Vec<ComplexFieldState>,
}

struct ComplexFieldState {
    in_result: bool,
    instr: String,
    result_xml: String,
    result_plain: String,
    first_rpr: Option<OdfTextStyleSpec>,
    first_r_style: Option<String>,
}

impl InlineCollector {
    fn target_buf(&mut self) -> &mut String {
        if let Some(top) = self.field_stack.last_mut()
            && top.in_result
        {
            return &mut top.result_xml;
        }
        &mut self.current
    }

    fn split_for_page_break(&mut self) {
        if let Some(top) = self.field_stack.last_mut()
            && top.in_result
        {
            return;
        }
        if self.current.is_empty() && self.segments.is_empty() && !self.pending_page_break {
            self.pending_page_break = true;
            return;
        }
        let finished = std::mem::take(&mut self.current);
        let prev_pb = self.pending_page_break;
        self.segments.push((prev_pb, finished));
        self.pending_page_break = true;
    }

    fn finish(mut self) -> Vec<(bool, String)> {
        if !self.current.is_empty() || self.pending_page_break || self.segments.is_empty() {
            self.segments.push((self.pending_page_break, self.current));
        }
        self.segments
    }
}

fn emit_para_inline_segments(
    p: &OoxmlElement,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<Vec<(bool, String)>, IoError> {
    let mut col = InlineCollector::default();
    let nodes: Vec<&OoxmlElement> = child_elements(p).filter(|e| !e.is_wml("pPr")).collect();
    emit_inline_elements(&nodes, &mut col, scope, ctx)?;
    if !col.field_stack.is_empty() {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "unclosed complex OOXML field emitted cached result",
        );
        while let Some(st) = col.field_stack.pop() {
            col.target_buf().push_str(&st.result_xml);
        }
    }
    Ok(col.finish())
}

fn emit_inline_elements(
    elems: &[&OoxmlElement],
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    emit_inline_elements_mce(elems, col, scope, ctx, 0)
}

fn emit_inline_elements_mce(
    elems: &[&OoxmlElement],
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
    depth: usize,
) -> Result<(), IoError> {
    if depth > MAX_MCE_DEPTH {
        return Ok(());
    }
    let mce = MceContext::standard();
    let expanded = mce.expand_element_slice(elems, &ctx.mce_scope, depth, MAX_MCE_DEPTH);
    for (el, item_scope) in expanded {
        ctx.cancel.check()?;
        let elem_scope = item_scope.push_element(el).into_owned();
        let prev_mce = std::mem::replace(&mut ctx.mce_scope, elem_scope);
        let res = emit_single_inline_elem(el, col, scope, ctx, &mce, depth);
        ctx.mce_scope = prev_mce;
        res?;
    }
    Ok(())
}

fn emit_single_inline_elem(
    el: &OoxmlElement,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
    mce: &MceContext,
    depth: usize,
) -> Result<(), IoError> {
    match (el.namespace.clone(), el.local_name.as_ref()) {
        (XmlNamespace::Wml, "r") => {
            let run_scope = ctx.mce_scope.clone();
            emit_run_elem(el, col, scope, ctx, mce, &run_scope)?;
        }
        (XmlNamespace::Wml, "hyperlink") => emit_hyperlink_elem(el, col, scope, ctx)?,
        (XmlNamespace::Wml, "fldSimple") => emit_fld_simple_elem(el, col, scope, ctx)?,
        (XmlNamespace::Wml, "bookmarkStart" | "bookmarkEnd") => {
            emit_bookmark_elem(el, col.target_buf(), ctx)?;
        }
        (XmlNamespace::Wml, "commentRangeStart" | "commentRangeEnd") => {
            emit_comment_range_marker(el, col.target_buf(), scope, ctx)?;
        }
        (XmlNamespace::Wml, "ins" | "moveTo") => {
            if el.is_wml("moveTo") {
                warn_loss(
                    ctx.warnings,
                    Some(ctx.owner_part.as_str()),
                    "tracked inline moveTo degraded to insertion in ODT export",
                );
            }
            let cid = ctx.revisions.register_insertion(el);
            let esc_cid = esc_attr(&cid, ctx.warnings)?;
            let _ = write!(
                col.target_buf(),
                r#"<text:change-start text:change-id="{esc_cid}"/>"#
            );
            let children: Vec<&OoxmlElement> = child_elements(el).collect();
            emit_inline_elements_mce(&children, col, scope, ctx, depth + 1)?;
            let _ = write!(
                col.target_buf(),
                r#"<text:change-end text:change-id="{esc_cid}"/>"#
            );
        }
        (XmlNamespace::Wml, "del" | "moveFrom") => {
            emit_inline_deletion(el, col, scope, ctx)?;
        }
        (XmlNamespace::Wml, "sdt") => {
            if let Some(content) = find_wml_child(el, "sdtContent") {
                let c_scope = ctx.mce_scope.push_element(content).into_owned();
                let prev_mce = std::mem::replace(&mut ctx.mce_scope, c_scope);
                let children: Vec<&OoxmlElement> = child_elements(content).collect();
                let res = emit_inline_elements_mce(&children, col, scope, ctx, depth + 1);
                ctx.mce_scope = prev_mce;
                res?;
            }
        }
        (XmlNamespace::Wml, "smartTag" | "customXml") => {
            let children: Vec<&OoxmlElement> = child_elements(el).collect();
            emit_inline_elements_mce(&children, col, scope, ctx, depth + 1)?;
        }
        (XmlNamespace::Wml, "drawing") => {
            let mut d_ctx = DrawingEmitCtx {
                pkg: ctx.pkg,
                owner_part: &ctx.owner_part,
                auto_scope: ctx.styles.auto_scope_mut(scope).0,
                media: ctx.media,
                cancel: ctx.cancel,
                warnings: ctx.warnings,
            };
            let xml = export_w_drawing(el, &mut d_ctx)?;
            col.target_buf().push_str(&xml);
        }
        (XmlNamespace::Wml, "pict") => {
            let mut d_ctx = DrawingEmitCtx {
                pkg: ctx.pkg,
                owner_part: &ctx.owner_part,
                auto_scope: ctx.styles.auto_scope_mut(scope).0,
                media: ctx.media,
                cancel: ctx.cancel,
                warnings: ctx.warnings,
            };
            let xml = export_vml_pict(el, &mut d_ctx)?;
            col.target_buf().push_str(&xml);
        }
        (XmlNamespace::Omml, _) => {
            let txt = collect_element_text(el);
            if !txt.is_empty() {
                write_odf_text_with_ws(&txt, col.target_buf(), ctx.warnings)?;
                warn_loss(
                    ctx.warnings,
                    Some(ctx.owner_part.as_str()),
                    "OMML math expression degraded to plain text in ODT export",
                );
            }
        }
        _ => {}
    }
    Ok(())
}

fn emit_inline_deletion(
    el: &OoxmlElement,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if el.is_wml("moveFrom") {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "tracked inline moveFrom degraded to deletion in ODT export",
        );
    }
    let prev_pts = std::mem::take(&mut ctx.para_text_spec);
    let mut del_col = InlineCollector::default();
    let children: Vec<&OoxmlElement> = child_elements(el).collect();
    let emit_res = emit_inline_elements(&children, &mut del_col, scope, ctx);
    ctx.para_text_spec = prev_pts;
    emit_res?;
    let del_runs: String = del_col.finish().into_iter().map(|(_, s)| s).collect();
    let deleted_xml = if del_runs.is_empty() {
        let plain = collect_element_text(el);
        let mut p_txt = String::new();
        if !plain.is_empty() {
            write_odf_text_with_ws(&plain, &mut p_txt, ctx.warnings)?;
        }
        format!("<text:p>{p_txt}</text:p>")
    } else {
        format!("<text:p>{del_runs}</text:p>")
    };
    let cid = ctx.revisions.register_deletion(el, deleted_xml);
    let esc_cid = esc_attr(&cid, ctx.warnings)?;
    let _ = write!(
        col.target_buf(),
        r#"<text:change text:change-id="{esc_cid}"/>"#
    );
    Ok(())
}

fn emit_run_elem(
    r: &OoxmlElement,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
    mce: &MceContext,
    mce_scope: &MceScope,
) -> Result<(), IoError> {
    let rpr = find_wml_child(r, "rPr");
    let rpr_change_id = rpr
        .and_then(|pr| find_wml_child(pr, "rPrChange"))
        .map(|rc| ctx.revisions.register_format_change(rc));

    if let Some(top) = col.field_stack.last_mut()
        && !top.in_result
        && !has_fld_char(r)
    {
        for child in child_elements(r) {
            if child.is_wml("instrText") {
                top.instr.push_str(&collect_element_text(child));
            }
        }
        return Ok(());
    }

    if has_fld_char(r) {
        for child in child_elements(r) {
            if child.is_wml("fldChar") {
                handle_fld_char(child, rpr, col, scope, ctx)?;
            } else if child.is_wml("instrText")
                && let Some(top) = col.field_stack.last_mut()
                && !top.in_result
            {
                top.instr.push_str(&collect_element_text(child));
            }
        }
        return Ok(());
    }

    if let Some(cid) = &rpr_change_id {
        let esc_cid = esc_attr(cid, ctx.warnings)?;
        let _ = write!(
            col.target_buf(),
            r#"<text:change-start text:change-id="{esc_cid}"/>"#
        );
    }

    let mut run_content = String::new();
    let logical = mce.logical_children(&r.children, mce_scope, 0, MAX_MCE_DEPTH);
    for item in logical.iter(mce_scope) {
        let Some(child) = item.node.as_element() else {
            continue;
        };
        if child.is_wml("rPr") {
            continue;
        }
        emit_run_child(child, rpr, &mut run_content, col, scope, ctx)?;
    }

    flush_run_content(rpr, &mut run_content, col, scope, ctx)?;

    if let Some(cid) = rpr_change_id {
        let esc_cid = esc_attr(&cid, ctx.warnings)?;
        let _ = write!(
            col.target_buf(),
            r#"<text:change-end text:change-id="{esc_cid}"/>"#
        );
    }
    Ok(())
}

fn has_fld_char(r: &OoxmlElement) -> bool {
    child_elements(r).any(|e| e.is_wml("fldChar"))
}

fn handle_fld_char(
    fld_char: &OoxmlElement,
    rpr: Option<&OoxmlElement>,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    match fld_char.wml_attr("fldCharType") {
        Some("begin") => {
            col.field_stack.push(ComplexFieldState {
                in_result: false,
                instr: String::new(),
                result_xml: String::new(),
                result_plain: String::new(),
                first_rpr: rpr.map(|p| OdfTextStyleSpec::from_rpr_elem(p, &ctx.styles.theme)),
                first_r_style: rpr
                    .and_then(|p| find_wml_child(p, "rStyle"))
                    .and_then(|e| e.wml_attr("val"))
                    .map(str::to_owned),
            });
        }
        Some("separate") => {
            if let Some(top) = col.field_stack.last_mut() {
                top.in_result = true;
            }
        }
        Some("end") => {
            if let Some(top) = col.field_stack.pop() {
                let emitted = resolve_field_to_odf(
                    &top.instr,
                    &top.result_xml,
                    &top.result_plain,
                    top.first_rpr.as_ref(),
                    top.first_r_style.as_deref(),
                    scope,
                    ctx,
                )?;
                col.target_buf().push_str(&emitted);
            }
        }
        _ => {}
    }
    Ok(())
}

fn flush_run_content(
    rpr: Option<&OoxmlElement>,
    run_content: &mut String,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if !run_content.is_empty() {
        let pending = std::mem::take(run_content);
        let styled = wrap_with_run_style(rpr, pending, scope, ctx)?;
        col.target_buf().push_str(&styled);
    }
    Ok(())
}

fn emit_run_child(
    child: &OoxmlElement,
    rpr: Option<&OoxmlElement>,
    run_content: &mut String,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if child.is_wml("t") || child.is_wml("delText") {
        let raw = collect_element_text(child);
        let text = if col.trim_one_leading_space {
            col.trim_one_leading_space = false;
            raw.strip_prefix(' ').unwrap_or(&raw)
        } else {
            raw.as_str()
        };
        if let Some(top) = col.field_stack.last_mut()
            && top.in_result
        {
            top.result_plain.push_str(text);
        }
        write_odf_text_with_ws(text, run_content, ctx.warnings)?;
        return Ok(());
    }
    col.trim_one_leading_space = false;
    match (child.namespace.clone(), child.local_name.as_ref()) {
        (XmlNamespace::Wml, "tab") => run_content.push_str("<text:tab/>"),
        (XmlNamespace::Wml, "cr") => run_content.push_str("<text:line-break/>"),
        (XmlNamespace::Wml, "softHyphen") => run_content.push('\u{00AD}'),
        (XmlNamespace::Wml, "noBreakHyphen") => run_content.push('\u{2011}'),
        (XmlNamespace::Wml, "br") => {
            if child.wml_attr("type") == Some("page") {
                flush_run_content(rpr, run_content, col, scope, ctx)?;
                col.split_for_page_break();
            } else {
                run_content.push_str("<text:line-break/>");
            }
        }
        (XmlNamespace::Wml, "sym") => {
            let font_latin = rpr
                .and_then(|pr| find_wml_child(pr, "rFonts"))
                .and_then(|f| f.wml_attr("ascii").or_else(|| f.wml_attr("hAnsi")));
            emit_w_sym(child, font_latin, run_content, ctx.warnings)?;
        }
        (XmlNamespace::Wml, "footnoteRef" | "endnoteRef") => {
            col.trim_one_leading_space = true;
        }
        (XmlNamespace::Wml, "footnoteReference" | "endnoteReference") => {
            if let Some(id) = child.wml_attr("id") {
                let is_endnote = child.local_name.as_ref() == "endnoteReference";
                let default_ref_style = if is_endnote {
                    "EndnoteReference"
                } else {
                    "FootnoteReference"
                };
                flush_run_content(rpr, run_content, col, scope, ctx)?;
                let mut note_xml = String::new();
                emit_note_ref(id, is_endnote, &mut note_xml, ctx)?;
                if !note_xml.is_empty() {
                    let r_style_id = rpr
                        .and_then(|pr| find_wml_child(pr, "rStyle"))
                        .and_then(|e| e.wml_attr("val"))
                        .filter(|s| *s != default_ref_style);
                    let direct_spec =
                        rpr.map(|pr| OdfTextStyleSpec::from_rpr_elem(pr, &ctx.styles.theme));
                    let wrapped = wrap_with_text_spec(
                        r_style_id,
                        direct_spec.as_ref(),
                        note_xml,
                        scope,
                        ctx,
                    )?;
                    col.target_buf().push_str(&wrapped);
                }
            }
        }
        (XmlNamespace::Wml, "commentReference") => {
            if let Some(id) = child.wml_attr("id") {
                flush_run_content(rpr, run_content, col, scope, ctx)?;
                emit_comment_tree(id, col.target_buf(), scope, ctx)?;
            }
        }
        (XmlNamespace::Wml, "drawing") => {
            let mut d_ctx = DrawingEmitCtx {
                pkg: ctx.pkg,
                owner_part: &ctx.owner_part,
                auto_scope: ctx.styles.auto_scope_mut(scope).0,
                media: ctx.media,
                cancel: ctx.cancel,
                warnings: ctx.warnings,
            };
            let xml = export_w_drawing(child, &mut d_ctx)?;
            run_content.push_str(&xml);
        }
        (XmlNamespace::Wml, "pict") => {
            let mut d_ctx = DrawingEmitCtx {
                pkg: ctx.pkg,
                owner_part: &ctx.owner_part,
                auto_scope: ctx.styles.auto_scope_mut(scope).0,
                media: ctx.media,
                cancel: ctx.cancel,
                warnings: ctx.warnings,
            };
            let xml = export_vml_pict(child, &mut d_ctx)?;
            run_content.push_str(&xml);
        }
        _ => {}
    }
    Ok(())
}

fn emit_w_sym(
    sym: &OoxmlElement,
    run_font: Option<&str>,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let hex = sym.wml_attr("char").unwrap_or_default();
    let Some(cp) = u32::from_str_radix(hex.trim(), 16).ok() else {
        return Ok(());
    };
    let Some(raw_ch) = char::from_u32(cp) else {
        return Ok(());
    };
    let font = sym.wml_attr("font").or(run_font);
    let mapped = font
        .and_then(detect_symbol_encoding)
        .map_or(raw_ch, |enc| remap_symbol_char(enc, raw_ch));
    let s = mapped.to_string();
    write_odf_text_with_ws(&s, out, warnings)
}

fn wrap_with_run_style(
    rpr: Option<&OoxmlElement>,
    inner_xml: String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<String, IoError> {
    let r_style_id = rpr
        .and_then(|pr| find_wml_child(pr, "rStyle"))
        .and_then(|e| e.wml_attr("val"));
    let direct_spec = rpr.map(|pr| OdfTextStyleSpec::from_rpr_elem(pr, &ctx.styles.theme));
    wrap_with_text_spec(r_style_id, direct_spec.as_ref(), inner_xml, scope, ctx)
}

fn wrap_with_text_spec(
    r_style_id: Option<&str>,
    direct_spec: Option<&OdfTextStyleSpec>,
    inner_xml: String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<String, IoError> {
    let parent_odf = r_style_id
        .and_then(|id| ctx.styles.odf_char_style_name(id))
        .map(str::to_owned);

    let mut effective_spec = OdfTextStyleSpec::default();
    if let Some(ov) = &ctx.cell_overrides {
        effective_spec.merge_from(&ov.text);
    }
    if let Some(ds) = direct_spec {
        effective_spec.merge_from(ds);
    }

    if effective_spec.is_empty() && parent_odf.is_none() {
        return Ok(inner_xml);
    }
    if parent_odf.is_none()
        && !ctx.para_text_spec.is_empty()
        && effective_spec == ctx.para_text_spec
    {
        return Ok(inner_xml);
    }

    let mut props_xml = String::new();
    let mut dummy_fonts = BTreeSet::new();
    effective_spec.write_xml(&mut props_xml, &mut dummy_fonts, ctx.warnings)?;

    let style_name = if props_xml.is_empty() {
        parent_odf.unwrap_or_default()
    } else {
        let (auto, fonts) = ctx.styles.auto_scope_mut(scope);
        fonts.extend(dummy_fonts);
        auto.register("text", "T", parent_odf.as_deref(), None, None, props_xml)?
    };
    if style_name.is_empty() {
        return Ok(inner_xml);
    }
    let esc_st = esc_attr(&style_name, ctx.warnings)?;
    Ok(format!(
        r#"<text:span text:style-name="{esc_st}">{inner_xml}</text:span>"#
    ))
}

fn emit_hyperlink_elem(
    hl: &OoxmlElement,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let mut inner_col = InlineCollector::default();
    let children: Vec<&OoxmlElement> = child_elements(hl).collect();
    emit_inline_elements(&children, &mut inner_col, scope, ctx)?;
    let inner_xml: String = inner_col.finish().into_iter().map(|(_, s)| s).collect();

    let rid = hl.attr(&XmlNamespace::Rels, "id");
    let anchor = hl.wml_attr("anchor").filter(|s| !s.is_empty());

    let resolved_href = if let Some(rel_id) = rid {
        match resolve_rel_by_id(ctx.pkg, &ctx.owner_part, rel_id) {
            Some(ResolvedRel::External(raw)) => sanitize_hyperlink_href(raw, anchor, ctx.warnings),
            _ => None,
        }
    } else {
        anchor.map(|a| format!("#{a}"))
    };

    let Some(href) = resolved_href else {
        if rid.is_some() {
            ctx.warnings.push(ImportWarning {
                kind: ImportWarningKind::Repair,
                part: Some(ctx.owner_part.as_str().to_owned()),
                message: "stripped unsafe or unresolvable hyperlink target during ODT export"
                    .to_owned(),
            });
        }
        col.target_buf().push_str(&inner_xml);
        return Ok(());
    };

    ctx.styles.need_hyperlink_style = true;
    let esc_href = esc_attr(&href, ctx.warnings)?;
    let _ = write!(
        col.target_buf(),
        r#"<text:a xlink:type="simple" xlink:href="{esc_href}" text:style-name="Internet_20_link">{inner_xml}</text:a>"#
    );
    Ok(())
}

fn sanitize_hyperlink_href(
    raw: &str,
    anchor: Option<&str>,
    _warnings: &mut WarningCollector,
) -> Option<String> {
    let base = sanitize_hyperlink_url(raw)?;
    if let Some(a) = anchor
        && !base.contains('#')
    {
        Some(format!("{base}#{a}"))
    } else {
        Some(base)
    }
}

fn emit_fld_simple_elem(
    fld: &OoxmlElement,
    col: &mut InlineCollector,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let instr = fld.wml_attr("instr").unwrap_or_default();
    let mut inner_col = InlineCollector::default();
    let children: Vec<&OoxmlElement> = child_elements(fld).collect();
    emit_inline_elements(&children, &mut inner_col, scope, ctx)?;
    let result_xml: String = inner_col.finish().into_iter().map(|(_, s)| s).collect();
    let result_plain = collect_element_text(fld);
    let first_rpr_elem = children
        .iter()
        .copied()
        .find(|c| c.is_wml("r"))
        .and_then(|r| find_wml_child(r, "rPr"));
    let first_rpr = first_rpr_elem.map(|p| OdfTextStyleSpec::from_rpr_elem(p, &ctx.styles.theme));
    let first_r_style = first_rpr_elem
        .and_then(|p| find_wml_child(p, "rStyle"))
        .and_then(|e| e.wml_attr("val"));
    let emitted = resolve_field_to_odf(
        instr,
        &result_xml,
        &result_plain,
        first_rpr.as_ref(),
        first_r_style,
        scope,
        ctx,
    )?;
    col.target_buf().push_str(&emitted);
    Ok(())
}

fn resolve_field_to_odf(
    instr: &str,
    result_xml: &str,
    result_plain: &str,
    first_rpr: Option<&OdfTextStyleSpec>,
    first_r_style: Option<&str>,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<String, IoError> {
    let trimmed = instr.trim();
    let Some(cmd) = trimmed.split_whitespace().next() else {
        return Ok(result_xml.to_owned());
    };
    let esc_plain = esc_text(result_plain, ctx.warnings)?;
    let upper = cmd.to_ascii_uppercase();

    let field_xml = match upper.as_str() {
        "PAGE" => format!(
            r#"<text:page-number text:select-page="current">{esc_plain}</text:page-number>"#
        ),
        "NUMPAGES" => format!("<text:page-count>{esc_plain}</text:page-count>"),
        "DATE" => format!("<text:date>{esc_plain}</text:date>"),
        "TIME" => format!("<text:time>{esc_plain}</text:time>"),
        "TITLE" => format!("<text:title>{esc_plain}</text:title>"),
        "AUTHOR" => format!("<text:initial-creator>{esc_plain}</text:initial-creator>"),
        "SUBJECT" => format!("<text:subject>{esc_plain}</text:subject>"),
        "FILENAME" => format!("<text:file-name>{esc_plain}</text:file-name>"),
        "REF" | "PAGEREF" => {
            let rest = trimmed.get(cmd.len()..).map(str::trim).unwrap_or_default();
            let target = extract_ref_target(rest);
            if !target.is_empty() {
                let is_page = upper == "PAGEREF" || trimmed.contains("\\p");
                let fmt = if is_page { "page" } else { "text" };
                let esc_ref = esc_attr(target, ctx.warnings)?;
                format!(
                    r#"<text:bookmark-ref text:reference-format="{fmt}" text:ref-name="{esc_ref}">{esc_plain}</text:bookmark-ref>"#
                )
            } else {
                result_xml.to_owned()
            }
        }
        "HYPERLINK" => {
            if let Some(href) = parse_hyperlink_field_target(trimmed) {
                ctx.styles.need_hyperlink_style = true;
                let esc_href = esc_attr(&href, ctx.warnings)?;
                return Ok(format!(
                    r#"<text:a xlink:type="simple" xlink:href="{esc_href}" text:style-name="Internet_20_link">{result_xml}</text:a>"#
                ));
            }
            warn_loss(
                ctx.warnings,
                Some(ctx.owner_part.as_str()),
                "unsafe or unparsed HYPERLINK field target degraded to plain display text",
            );
            return Ok(result_xml.to_owned());
        }
        _ => {
            warn_loss(
                ctx.warnings,
                Some(ctx.owner_part.as_str()),
                format!("unsupported OOXML field `{upper}` degraded to cached display text in ODT"),
            );
            return Ok(result_xml.to_owned());
        }
    };

    wrap_with_text_spec(first_r_style, first_rpr, field_xml, scope, ctx)
}

fn extract_ref_target(rest: &str) -> &str {
    let trimmed = rest.trim();
    if trimmed.starts_with('"') {
        return unquote_token(trimmed);
    }
    if let Some((before_switch, _)) = trimmed.split_once(" \\") {
        before_switch.trim()
    } else {
        trimmed
    }
}

fn parse_hyperlink_field_target(instr: &str) -> Option<String> {
    let rest = instr
        .trim()
        .strip_prefix("HYPERLINK")
        .or_else(|| instr.trim().get(9..))?
        .trim();
    if let Some(after_l) = rest.strip_prefix("\\l") {
        let anchor = unquote_token(after_l.trim());
        if anchor.is_empty() {
            None
        } else {
            Some(format!("#{anchor}"))
        }
    } else {
        let url_raw = unquote_token(rest);
        sanitize_hyperlink_url(url_raw)
    }
}

fn unquote_token(raw: &str) -> &str {
    let trimmed = raw.trim();
    if let Some(after_q) = trimmed.strip_prefix('"')
        && let Some(end) = after_q.find('"')
    {
        return &after_q[..end];
    }
    trimmed.split_whitespace().next().unwrap_or_default()
}

fn emit_bookmark_elem(
    bm: &OoxmlElement,
    out: &mut String,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let Some(id) = bm.wml_attr("id") else {
        return Ok(());
    };
    if bm.is_wml("bookmarkStart") {
        let Some(name) = bm.wml_attr("name").filter(|n| !n.is_empty()) else {
            return Ok(());
        };
        let esc_name = esc_attr(name, ctx.warnings)?;
        let _ = write!(out, r#"<text:bookmark-start text:name="{esc_name}"/>"#);
    } else if bm.is_wml("bookmarkEnd")
        && let Some(name) = ctx.bookmarks_by_id.get(id)
    {
        let esc_name = esc_attr(name, ctx.warnings)?;
        let _ = write!(out, r#"<text:bookmark-end text:name="{esc_name}"/>"#);
    }
    Ok(())
}

fn emit_comment_range_marker(
    el: &OoxmlElement,
    out: &mut String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let Some(id) = el.wml_attr("id") else {
        return Ok(());
    };
    if el.is_wml("commentRangeStart") {
        emit_comment_tree(id, out, scope, ctx)?;
    } else if el.is_wml("commentRangeEnd")
        && ctx.emitted_comments.contains(id)
        && ctx.emitted_comment_ends.insert(id.to_owned())
        && let Some(entry) = ctx.comments.by_id.get(id)
    {
        let esc_name = esc_attr(&entry.odf_name, ctx.warnings)?;
        let _ = write!(out, r#"<office:annotation-end office:name="{esc_name}"/>"#);
    }
    Ok(())
}

fn emit_comment_tree(
    id: &str,
    out: &mut String,
    scope: ExportStyleScope,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    if !ctx.emitted_comments.insert(id.to_owned()) {
        return Ok(());
    }
    let Some(entry) = ctx.comments.by_id.get(id) else {
        return Ok(());
    };
    let esc_name = esc_attr(&entry.odf_name, ctx.warnings)?;
    let resolved = if entry.summary.done { "true" } else { "false" };
    let _ = write!(
        out,
        r#"<office:annotation office:name="{esc_name}" loext:resolved="{resolved}""#
    );
    if let Some(parent_name) = &entry.parent_odf_name {
        let esc_parent = esc_attr(parent_name, ctx.warnings)?;
        let _ = write!(out, r#" loext:parent-name="{esc_parent}""#);
    }
    out.push('>');

    if !entry.summary.author.is_empty() {
        let esc_a = esc_text(&entry.summary.author, ctx.warnings)?;
        let _ = write!(out, "<dc:creator>{esc_a}</dc:creator>");
    }
    if let Some(date) = entry.summary.date.as_deref().filter(|s| !s.is_empty()) {
        let esc_d = esc_text(date, ctx.warnings)?;
        let _ = write!(out, "<dc:date>{esc_d}</dc:date>");
    }
    if let Some(initials) = entry.summary.initials.as_deref().filter(|s| !s.is_empty()) {
        let esc_i = esc_text(initials, ctx.warnings)?;
        let _ = write!(
            out,
            "<meta:creator-initials>{esc_i}</meta:creator-initials>"
        );
    }

    if let Some(cmt_elem) = entry.elem {
        let blocks: Vec<&OoxmlElement> = child_elements(cmt_elem).collect();
        if blocks.is_empty() {
            let esc_t = esc_text(&entry.summary.text, ctx.warnings)?;
            let _ = write!(out, "<text:p>{esc_t}</text:p>");
        } else {
            let prev_owner =
                std::mem::replace(&mut ctx.owner_part, ctx.comments.comments_part.clone());
            let prev_mce = std::mem::replace(
                &mut ctx.mce_scope,
                MceScope::from_part_and_container(
                    ctx.pkg.part(&ctx.comments.comments_part),
                    cmt_elem,
                ),
            );
            let prev_ov = ctx.cell_overrides.take();
            let prev_pts = std::mem::take(&mut ctx.para_text_spec);
            let prev_mp = ctx.pending_master_page.take();
            let prev_pg = ctx.pending_page_number.take();
            let prev_unc = std::mem::take(&mut ctx.unanchored_root_comments);
            let res = emit_story_block_slice(&blocks, out, scope, ctx);
            ctx.mce_scope = prev_mce;
            ctx.owner_part = prev_owner;
            ctx.cell_overrides = prev_ov;
            ctx.para_text_spec = prev_pts;
            ctx.pending_master_page = prev_mp;
            ctx.pending_page_number = prev_pg;
            ctx.unanchored_root_comments = prev_unc;
            res?;
        }
    } else {
        let esc_t = esc_text(&entry.summary.text, ctx.warnings)?;
        let _ = write!(out, "<text:p>{esc_t}</text:p>");
    }
    out.push_str("</office:annotation>");

    if let Some(reply_ids) = ctx.comments.children_by_parent.get(id) {
        for reply_id in reply_ids {
            emit_comment_tree(reply_id, out, scope, ctx)?;
        }
    }
    Ok(())
}

fn emit_note_ref(
    id: &str,
    is_endnote: bool,
    out: &mut String,
    ctx: &mut StoryCtx<'_>,
) -> Result<(), IoError> {
    let (note_elem, note_part) = if is_endnote {
        (
            ctx.notes.endnotes.get(id).copied(),
            &ctx.notes.endnotes_part,
        )
    } else {
        (
            ctx.notes.footnotes.get(id).copied(),
            &ctx.notes.footnotes_part,
        )
    };
    let Some(elem) = note_elem else {
        return Ok(());
    };
    if ctx.note_depth >= 2 {
        warn_loss(
            ctx.warnings,
            Some(ctx.owner_part.as_str()),
            "nested footnote/endnote reference omitted in ODT export",
        );
        return Ok(());
    }

    let (class_str, prefix, seq) = if is_endnote {
        ctx.styles.need_endnote_ref_style = true;
        ctx.revisions.next_en_num = ctx.revisions.next_en_num.saturating_add(1);
        ("endnote", "end", ctx.revisions.next_en_num)
    } else {
        ctx.styles.need_footnote_ref_style = true;
        ctx.revisions.next_fn_num = ctx.revisions.next_fn_num.saturating_add(1);
        ("footnote", "ftn", ctx.revisions.next_fn_num)
    };
    let esc_nid = esc_attr(
        &format!("{prefix}{}", sanitize_odf_ncname(id, "n")),
        ctx.warnings,
    )?;
    let _ = write!(
        out,
        r#"<text:note text:id="{esc_nid}" text:note-class="{class_str}"><text:note-citation>{seq}</text:note-citation><text:note-body>"#
    );

    let blocks: Vec<&OoxmlElement> = child_elements(elem).collect();
    let prev_owner = std::mem::replace(&mut ctx.owner_part, note_part.clone());
    let prev_mce = std::mem::replace(
        &mut ctx.mce_scope,
        MceScope::from_part_and_container(ctx.pkg.part(note_part), elem),
    );
    let prev_ov = ctx.cell_overrides.take();
    let prev_pts = std::mem::take(&mut ctx.para_text_spec);
    let prev_mp = ctx.pending_master_page.take();
    let prev_pg = ctx.pending_page_number.take();
    let prev_unc = std::mem::take(&mut ctx.unanchored_root_comments);
    ctx.note_depth += 1;
    let res = if blocks.is_empty() {
        out.push_str("<text:p/>");
        Ok(())
    } else {
        emit_story_block_slice(&blocks, out, ExportStyleScope::Content, ctx)
    };
    ctx.note_depth -= 1;
    ctx.mce_scope = prev_mce;
    ctx.owner_part = prev_owner;
    ctx.cell_overrides = prev_ov;
    ctx.para_text_spec = prev_pts;
    ctx.pending_master_page = prev_mp;
    ctx.pending_page_number = prev_pg;
    ctx.unanchored_root_comments = prev_unc;
    res?;

    out.push_str("</text:note-body></text:note>");
    Ok(())
}

/// Encodes plain text for ODF `<text:p>`/`<text:span>`, preserving leading, trailing, and multi-spaces per ODF §6.1.2.
pub(super) fn write_odf_text_with_ws(
    text: &str,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    let mut chunk = String::new();
    let mut chars = text.chars().peekable();
    let mut is_start = true;

    while let Some(ch) = chars.next() {
        match ch {
            '\t' => {
                flush_escaped_chunk(&mut chunk, out, warnings)?;
                out.push_str("<text:tab/>");
                is_start = true;
            }
            '\n' => {
                flush_escaped_chunk(&mut chunk, out, warnings)?;
                out.push_str("<text:line-break/>");
                is_start = true;
            }
            '\r' => {}
            ' ' => {
                let mut count = 1usize;
                while chars.peek() == Some(&' ') {
                    chars.next();
                    count += 1;
                }
                let at_end = chars.peek().is_none();
                flush_escaped_chunk(&mut chunk, out, warnings)?;
                if is_start || at_end {
                    emit_odf_spaces(count, out);
                } else if count == 1 {
                    out.push(' ');
                } else {
                    out.push(' ');
                    emit_odf_spaces(count - 1, out);
                }
                is_start = false;
            }
            other => {
                chunk.push(other);
                is_start = false;
            }
        }
    }
    flush_escaped_chunk(&mut chunk, out, warnings)?;
    let _ = attr_any_ns;
    Ok(())
}

fn flush_escaped_chunk(
    chunk: &mut String,
    out: &mut String,
    warnings: &mut WarningCollector,
) -> Result<(), IoError> {
    if !chunk.is_empty() {
        let esc = esc_text(chunk, warnings)?;
        out.push_str(&esc);
        chunk.clear();
    }
    Ok(())
}

fn emit_odf_spaces(mut remaining: usize, out: &mut String) {
    while remaining > 0 {
        let step = remaining.min(MAX_ODT_SPACE_COUNT);
        if step == 1 {
            out.push_str("<text:s/>");
        } else {
            let _ = write!(out, r#"<text:s text:c="{step}"/>"#);
        }
        remaining -= step;
    }
}

#[cfg(test)]
mod tests {
    use rocx_contracts::ResourceLimits;
    use rocx_store::{
        MC_NS, OPC_CONTENT_TYPES_NS, OPC_RELS_NS, OoxmlPackage, REL_TYPE_OFFICE_DOCUMENT, WML_NS,
        WPS_NS, write_zip_deterministic,
    };

    use crate::odt::export::export_document_to_odt;
    use crate::{ExportContext, ExportOptions};

    #[test]
    fn odt_story_export_evaluates_choice_requires_and_process_content() {
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}" xmlns:wps="{WPS_NS}" xmlns:ext="urn:example:ext" xmlns:qual="urn:example:qual"
  mc:Ignorable="ext qual" mc:ProcessContent="ext:* qual:keep">
  <w:body>
    <ext:blockWrap>
      <w:p>
        <ext:inline><w:r><w:t>OdtWild</w:t></w:r></ext:inline>
        <qual:keep><w:r><w:t>OdtQual</w:t></w:r></qual:keep>
        <qual:drop><w:r><w:t>OdtDrop</w:t></w:r></qual:drop>
        <mc:AlternateContent>
          <mc:Choice Requires="ext"><w:r><w:t>OdtBadChoice</w:t></w:r></mc:Choice>
          <mc:Choice Requires="wps"><w:r><w:t>OdtGoodChoice</w:t></w:r></mc:Choice>
          <mc:Fallback><w:r><w:t>OdtUnusedFallback</w:t></w:r></mc:Fallback>
        </mc:AlternateContent>
        <mc:AlternateContent>
          <mc:Choice Requires="ext"><w:r><w:t>OdtHidden</w:t></w:r></mc:Choice>
          <mc:Fallback><w:r><w:t>OdtUsedFallback</w:t></w:r></mc:Fallback>
        </mc:AlternateContent>
      </w:p>
    </ext:blockWrap>
  </w:body>
</w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
        let artifact = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("odt export");
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(artifact.bytes)).unwrap();
        let mut content_xml = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("content.xml").unwrap(), &mut content_xml)
            .unwrap();
        assert!(content_xml.contains("OdtWild"), "{content_xml}");
        assert!(content_xml.contains("OdtQual"), "{content_xml}");
        assert!(content_xml.contains("OdtGoodChoice"), "{content_xml}");
        assert!(content_xml.contains("OdtUsedFallback"), "{content_xml}");
        assert!(!content_xml.contains("OdtDrop"), "{content_xml}");
        assert!(!content_xml.contains("OdtBadChoice"), "{content_xml}");
        assert!(!content_xml.contains("OdtUnusedFallback"), "{content_xml}");
        assert!(!content_xml.contains("OdtHidden"), "{content_xml}");
    }

    #[test]
    fn odt_story_export_propagates_ancestor_and_wrapper_mce_scopes() {
        let doc_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="{WML_NS}" xmlns:mc="{MC_NS}">
  <w:body xmlns:bext="urn:example:body-ext" mc:Ignorable="bext" mc:ProcessContent="bext:*">
    <w:sdt xmlns:sdtext="urn:example:sdt-ext" mc:Ignorable="sdtext" mc:ProcessContent="sdtext:*">
      <w:sdtContent>
        <w:ins w:id="1" w:author="Tester" xmlns:insext="urn:example:ins-ext" mc:Ignorable="insext" mc:ProcessContent="insext:*">
          <w:p>
            <bext:wrap><sdtext:wrap><insext:wrap>
              <mc:AlternateContent xmlns:inner="urn:example:inner" mc:Ignorable="inner" mc:ProcessContent="inner:*">
                <mc:Choice Requires="w">
                  <inner:box><w:hyperlink w:anchor="bm1"><inner:inlink><w:r><w:t>OdtWrapperScope</w:t></w:r></inner:inlink></w:hyperlink></inner:box>
                </mc:Choice>
              </mc:AlternateContent>
            </insext:wrap></sdtext:wrap></bext:wrap>
          </w:p>
        </w:ins>
      </w:sdtContent>
    </w:sdt>
    <w:tbl>
      <w:tr>
        <w:tc>
          <w:p>
            <bext:cellWrap>
              <mc:AlternateContent xmlns:cellinner="urn:example:cell-inner" mc:Ignorable="cellinner" mc:ProcessContent="cellinner:*">
                <mc:Choice Requires="w">
                  <cellinner:box><w:r><w:t>OdtCellScope</w:t></w:r></cellinner:box>
                </mc:Choice>
              </mc:AlternateContent>
            </bext:cellWrap>
          </w:p>
        </w:tc>
      </w:tr>
    </w:tbl>
  </w:body>
</w:document>"#
        );
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(r#"<Relationships xmlns="{OPC_RELS_NS}"/>"#);
        let zip = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            ("word/_rels/document.xml.rels".to_owned(), doc_rels.as_bytes()),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&zip, &ResourceLimits::DEFAULT).expect("pkg");
        let artifact = export_document_to_odt(
            &ExportContext {
                package: &pkg,
                layout: None,
                fonts: None,
            },
            &ExportOptions::default(),
        )
        .expect("odt export");
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(artifact.bytes)).unwrap();
        let mut content_xml = String::new();
        std::io::Read::read_to_string(&mut archive.by_name("content.xml").unwrap(), &mut content_xml)
            .unwrap();
        assert!(content_xml.contains("OdtWrapperScope"), "{content_xml}");
        assert!(content_xml.contains("OdtCellScope"), "{content_xml}");
    }
}
