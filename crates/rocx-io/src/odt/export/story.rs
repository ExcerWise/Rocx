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
use crate::odt::export::drawings::{
    DrawingEmitCtx, MediaRegistry, export_vml_pict, export_w_drawing,
};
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

mod blocks;
pub(super) use self::blocks::emit_story_block_slice;
use self::blocks::{collect_comment_marker_ids, index_notes_map};

mod child;
use self::child::{
    build_effective_para_spec, emit_para_inline_segments, is_synthetic_note_spacer_run,
    is_text_bearing_run, register_para_auto_style, resolve_para_list_info,
    resolve_para_outline_level, wrap_with_text_spec,
};

mod comment_tree;
pub(super) use self::comment_tree::write_odf_text_with_ws;
use self::comment_tree::{
    emit_bookmark_elem, emit_comment_range_marker, emit_comment_tree, emit_note_ref,
    resolve_field_to_odf,
};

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
    pub(super) zotero_seq: u64,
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

struct ParaEmitMeta<'a> {
    p_style_id: Option<&'a str>,
    para_text_spec: &'a OdfTextStyleSpec,
    outline_level: Option<u8>,
    pending: (Option<String>, Option<u32>),
    leading_comments: String,
    ppr_change_id: Option<String>,
    break_after_page: bool,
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

#[cfg(test)]
mod tests;
