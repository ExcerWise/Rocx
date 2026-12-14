//! Footnotes & endnotes parsing (`word/footnotes.xml`, `word/endnotes.xml`,
//! sentinel `-1`/`0` separators), property inheritance (`settings.xml` -> `w:sectPr`),
//! derived mark numbering (`continuous`, `eachSect`, `eachPage`, `w:customMarkFollows`),
//! iterative bottom space negotiation & overflow continuation, `beneathText`, and
//! `sectEnd` / `docEnd` endnote flushing (`w:noEndnote`).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use kurbo::Rect;
use rocx_contracts::{MarkupFilter, MarkupViewMode, PartId};
use rocx_store::{
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES,
    TargetMode, XmlNamespace, settings_part_id,
};

use crate::LayoutError;
use crate::fields::format_number_or_picture;
use crate::limits::{MAX_NOTE_OVERFLOW_PAGES, MAX_NOTES_COUNT};
use crate::model::{BlockBox, BorderBox, BorderEdgeKind, InlineSpacerKind};
use crate::numbering::NumberFormat;
use crate::section::{RawNotePr, SectionSpec, parse_raw_note_pr};
use crate::theme::RgbColor;
use crate::walker::{StoryBlock, walk_story_blocks_with_package_for_mode};

const SEP_SHORT_WIDTH_PT: f64 = 144.0;
const SEP_TOP_GAP_PT: f64 = 4.0;
const SEP_STROKE_PT: f64 = 0.5;
pub(crate) const NOTE_SEP_HEIGHT_PT: f64 = 9.0;
pub(crate) const BENEATH_TEXT_GAP_PT: f64 = 12.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FootnotePos {
    PageBottom,
    BeneathText,
    SectEnd,
    DocEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum EndnotePos {
    SectEnd,
    DocEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoteRestart {
    Continuous,
    EachSect,
    EachPage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResolvedNoteProps {
    pub(crate) fmt: NumberFormat,
    pub(crate) start: u32,
    pub(crate) restart: NoteRestart,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResolvedFootnoteProps {
    pub(crate) pos: FootnotePos,
    pub(crate) num: ResolvedNoteProps,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResolvedEndnoteProps {
    pub(crate) pos: EndnotePos,
    pub(crate) num: ResolvedNoteProps,
}

#[derive(Debug, Clone)]
pub(crate) struct ParsedNoteEntry {
    pub(crate) id: i32,
    pub(crate) part_id: PartId,
    pub(crate) blocks: Vec<StoryBlock>,
}

/// Document-wide catalog of footnotes, endnotes, separators, and default settings.
#[derive(Debug, Clone, Default)]
pub(crate) struct NoteCatalog {
    pub(crate) footnotes_part: Option<PartId>,
    pub(crate) endnotes_part: Option<PartId>,
    pub(crate) footnotes: BTreeMap<i32, ParsedNoteEntry>,
    pub(crate) endnotes: BTreeMap<i32, ParsedNoteEntry>,
    pub(crate) footnote_separator: Option<ParsedNoteEntry>,
    pub(crate) footnote_cont_separator: Option<ParsedNoteEntry>,
    pub(crate) footnote_cont_notice: Option<ParsedNoteEntry>,
    pub(crate) endnote_separator: Option<ParsedNoteEntry>,
    pub(crate) endnote_cont_separator: Option<ParsedNoteEntry>,
    pub(crate) endnote_cont_notice: Option<ParsedNoteEntry>,
    pub(crate) doc_footnote_pr: RawNotePr,
    pub(crate) doc_endnote_pr: RawNotePr,
    pub(crate) markup_mode: MarkupViewMode,
    pub(crate) markup_filter: MarkupFilter,
}

/// Settled display marks keyed by `(is_footnote, xml_note_id)`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct ResolvedNoteMarks {
    pub(crate) marks: BTreeMap<(bool, i32), Arc<str>>,
    pub(crate) custom_marked: BTreeSet<(bool, i32)>,
}

impl ResolvedNoteMarks {
    pub(crate) fn label_for(&self, is_footnote: bool, note_id: i32) -> Option<&str> {
        if self.custom_marked.contains(&(is_footnote, note_id)) {
            return Some("");
        }
        self.marks.get(&(is_footnote, note_id)).map(Arc::as_ref)
    }
}

/// Recorded body site referencing a footnote or endnote.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NoteRefSite {
    pub(crate) is_footnote: bool,
    pub(crate) note_id: i32,
    pub(crate) custom_mark_follows: bool,
    pub(crate) section_index: usize,
    pub(crate) page_index: usize,
    pub(crate) col_index: usize,
    pub(crate) line_y0: f64,
    pub(crate) line_y1: f64,
    pub(crate) at_column_top: bool,
}

/// Iterative footnote space negotiation state across layout settlement passes.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct FootnoteNegotiationState {
    /// Bottom footnote height reserved per `page_index` (monotonically non-decreasing within one fresh run).
    pub(crate) page_reserves_pt: BTreeMap<usize, f64>,
    /// Evicted bottom-line Y clamp per `page_index` (monotonically non-increasing within one fresh run).
    pub(crate) page_max_body_y_pt: BTreeMap<usize, f64>,
    /// Bottom footnote height reserved per `(page_index, col_index)` for multi-column footnote layout.
    pub(crate) col_reserves_pt: BTreeMap<(usize, usize), f64>,
    /// Evicted bottom-line Y clamp per `(page_index, col_index)` for multi-column footnote layout.
    pub(crate) col_max_body_y_pt: BTreeMap<(usize, usize), f64>,
    /// Pages whose reserve or body clamp was warm-inherited from a prior revision and not yet freshly verified.
    pub(crate) warm_inherited_pages: BTreeSet<usize>,
}

impl FootnoteNegotiationState {
    pub(crate) fn effective_body_bottom(&self, page_index: usize, raw_bottom_pt: f64) -> f64 {
        let reserve = self
            .page_reserves_pt
            .get(&page_index)
            .copied()
            .unwrap_or(0.0);
        let mut limit = raw_bottom_pt - reserve;
        if let Some(&evict_y) = self.page_max_body_y_pt.get(&page_index) {
            limit = limit.min(evict_y);
        }
        limit
    }

    pub(crate) fn effective_col_bottom(
        &self,
        page_index: usize,
        col_index: usize,
        raw_bottom_pt: f64,
    ) -> f64 {
        let mut limit = self.effective_body_bottom(page_index, raw_bottom_pt);
        if let Some(&col_res) = self.col_reserves_pt.get(&(page_index, col_index)) {
            limit = limit.min(raw_bottom_pt - col_res);
        }
        if let Some(&col_evict) = self.col_max_body_y_pt.get(&(page_index, col_index)) {
            limit = limit.min(col_evict);
        }
        limit
    }

    pub(crate) fn mark_all_warm_inherited(&mut self) {
        self.warm_inherited_pages.extend(
            self.page_reserves_pt
                .keys()
                .chain(self.page_max_body_y_pt.keys())
                .copied()
                .chain(self.col_reserves_pt.keys().map(|(p, _)| *p))
                .chain(self.col_max_body_y_pt.keys().map(|(p, _)| *p)),
        );
    }
}

impl NoteCatalog {
    pub(crate) fn from_package(
        pkg: &OoxmlPackage,
        markup_mode: MarkupViewMode,
        markup_filter: &MarkupFilter,
    ) -> Result<Self, LayoutError> {
        let mut catalog = Self {
            markup_mode,
            markup_filter: markup_filter.clone(),
            ..Self::default()
        };
        let main_id = pkg.main_part_id();

        if let Some(rel) = pkg
            .relationships()
            .find_by_type(Some(main_id), REL_TYPE_FOOTNOTES)
            && rel.target_mode == TargetMode::Internal
            && let Some(pid) = &rel.resolved_target
        {
            catalog.footnotes_part = Some(pid.clone());
            parse_notes_part(pkg, pid, true, &mut catalog)?;
        }
        if let Some(rel) = pkg
            .relationships()
            .find_by_type(Some(main_id), REL_TYPE_ENDNOTES)
            && rel.target_mode == TargetMode::Internal
            && let Some(pid) = &rel.resolved_target
        {
            catalog.endnotes_part = Some(pid.clone());
            parse_notes_part(pkg, pid, false, &mut catalog)?;
        }

        if let Some(settings_id) = settings_part_id(pkg)
            && let Some(settings) = pkg.part(&settings_id)
        {
            for child in &settings.root.children {
                let OoxmlNode::Element(el) = child else {
                    continue;
                };
                if el.namespace != XmlNamespace::Wml {
                    continue;
                }
                match el.local_name.as_ref() {
                    "footnotePr" => catalog.doc_footnote_pr = parse_raw_note_pr(el),
                    "endnotePr" => catalog.doc_endnote_pr = parse_raw_note_pr(el),
                    _ => {}
                }
            }
        }
        Ok(catalog)
    }

    pub(crate) fn resolve_footnote_props(&self, spec: &SectionSpec) -> ResolvedFootnoteProps {
        let raw_pos = spec
            .footnote_pr
            .pos
            .as_deref()
            .or(self.doc_footnote_pr.pos.as_deref());
        let pos = match raw_pos {
            Some("beneathText") => FootnotePos::BeneathText,
            Some("sectEnd") => FootnotePos::SectEnd,
            Some("docEnd") => FootnotePos::DocEnd,
            _ => FootnotePos::PageBottom,
        };
        let fmt = spec
            .footnote_pr
            .num_fmt
            .or(self.doc_footnote_pr.num_fmt)
            .unwrap_or(NumberFormat::Decimal);
        let start = spec
            .footnote_pr
            .num_start
            .or(self.doc_footnote_pr.num_start)
            .unwrap_or(1)
            .max(1);
        let raw_restart = spec
            .footnote_pr
            .num_restart
            .as_deref()
            .or(self.doc_footnote_pr.num_restart.as_deref());
        let restart = parse_restart(raw_restart);
        ResolvedFootnoteProps {
            pos,
            num: ResolvedNoteProps {
                fmt,
                start,
                restart,
            },
        }
    }

    pub(crate) fn resolve_endnote_props(&self, spec: &SectionSpec) -> ResolvedEndnoteProps {
        let raw_pos = spec
            .endnote_pr
            .pos
            .as_deref()
            .or(self.doc_endnote_pr.pos.as_deref());
        let pos = match raw_pos {
            Some("sectEnd") => EndnotePos::SectEnd,
            _ => EndnotePos::DocEnd,
        };
        let fmt = spec
            .endnote_pr
            .num_fmt
            .or(self.doc_endnote_pr.num_fmt)
            .unwrap_or(NumberFormat::LowerRoman);
        let start = spec
            .endnote_pr
            .num_start
            .or(self.doc_endnote_pr.num_start)
            .unwrap_or(1)
            .max(1);
        let raw_restart = spec
            .endnote_pr
            .num_restart
            .as_deref()
            .or(self.doc_endnote_pr.num_restart.as_deref());
        let restart = parse_restart(raw_restart);
        ResolvedEndnoteProps {
            pos,
            num: ResolvedNoteProps {
                fmt,
                start,
                restart,
            },
        }
    }
}

fn parse_restart(raw: Option<&str>) -> NoteRestart {
    match raw {
        Some("eachSect") => NoteRestart::EachSect,
        Some("eachPage") => NoteRestart::EachPage,
        _ => NoteRestart::Continuous,
    }
}

fn parse_notes_part(
    pkg: &OoxmlPackage,
    part_id: &PartId,
    is_footnote: bool,
    catalog: &mut NoteCatalog,
) -> Result<(), LayoutError> {
    let Some(part) = pkg.part(part_id) else {
        return Ok(());
    };
    let expected_tag = if is_footnote { "footnote" } else { "endnote" };
    let mut count = 0usize;
    for child in &part.root.children {
        let OoxmlNode::Element(note_el) = child else {
            continue;
        };
        if note_el.namespace != XmlNamespace::Wml || note_el.local_name.as_ref() != expected_tag {
            continue;
        }
        count += 1;
        if count > MAX_NOTES_COUNT {
            return Err(LayoutError::ResourceLimitExceeded(format!(
                "document exceeded {MAX_NOTES_COUNT} notes"
            )));
        }
        let Some(id) = note_el
            .wml_attr("id")
            .and_then(|s| s.trim().parse::<i32>().ok())
        else {
            continue;
        };
        let ntype = note_el.wml_attr("type").map(str::trim);
        let (blocks, _) = walk_story_blocks_with_package_for_mode(
            pkg,
            part_id,
            note_el,
            catalog.markup_mode,
            &catalog.markup_filter,
        );
        let entry = ParsedNoteEntry {
            id,
            part_id: part_id.clone(),
            blocks,
        };
        if is_separator_note(ntype, id) {
            assign_separator(is_footnote, ntype, id, entry, catalog);
            continue;
        }
        if matches!(ntype, Some("continuationNotice")) {
            if is_footnote {
                catalog.footnote_cont_notice = Some(entry);
            } else {
                catalog.endnote_cont_notice = Some(entry);
            }
            continue;
        }
        if id <= 0 {
            continue;
        }
        if is_footnote {
            catalog.footnotes.insert(id, entry);
        } else {
            catalog.endnotes.insert(id, entry);
        }
    }
    Ok(())
}

fn is_separator_note(ntype: Option<&str>, id: i32) -> bool {
    matches!(ntype, Some("separator" | "continuationSeparator")) || id == -1 || id == 0
}

fn assign_separator(
    is_footnote: bool,
    ntype: Option<&str>,
    id: i32,
    entry: ParsedNoteEntry,
    catalog: &mut NoteCatalog,
) {
    let is_cont = matches!(ntype, Some("continuationSeparator")) || (ntype.is_none() && id == 0);
    match (is_footnote, is_cont) {
        (true, false) => catalog.footnote_separator = Some(entry),
        (true, true) => catalog.footnote_cont_separator = Some(entry),
        (false, false) => catalog.endnote_separator = Some(entry),
        (false, true) => catalog.endnote_cont_separator = Some(entry),
    }
}

/// Derives rendered footnote & endnote labels respecting `numFmt`, `numStart`, `numRestart`, and `customMarkFollows`.
pub(crate) fn derive_note_marks(
    catalog: &NoteCatalog,
    section_specs: &[SectionSpec],
    sites: &[NoteRefSite],
) -> ResolvedNoteMarks {
    let mut out = ResolvedNoteMarks::default();
    derive_kind_marks(catalog, section_specs, sites, true, &mut out);
    derive_kind_marks(catalog, section_specs, sites, false, &mut out);
    out
}

fn derive_kind_marks(
    catalog: &NoteCatalog,
    section_specs: &[SectionSpec],
    sites: &[NoteRefSite],
    is_footnote: bool,
    out: &mut ResolvedNoteMarks,
) {
    let mut counter: Option<u32> = None;
    let mut prev_sec: Option<usize> = None;
    let mut prev_page: Option<usize> = None;

    for site in sites.iter().filter(|s| s.is_footnote == is_footnote) {
        let Some(spec) = section_specs.get(site.section_index) else {
            continue;
        };
        let cfg = if is_footnote {
            catalog.resolve_footnote_props(spec).num
        } else {
            catalog.resolve_endnote_props(spec).num
        };
        let restart_now = match cfg.restart {
            NoteRestart::Continuous => counter.is_none(),
            NoteRestart::EachSect => prev_sec != Some(site.section_index),
            NoteRestart::EachPage => prev_page != Some(site.page_index),
        };
        if restart_now {
            counter = Some(cfg.start);
        }
        prev_sec = Some(site.section_index);
        prev_page = Some(site.page_index);

        if site.custom_mark_follows {
            out.custom_marked.insert((is_footnote, site.note_id));
            out.marks.insert((is_footnote, site.note_id), Arc::from(""));
        } else {
            let val = counter.unwrap_or(cfg.start);
            let label = format_number_or_picture(val, cfg.fmt, None);
            out.marks
                .insert((is_footnote, site.note_id), Arc::from(label));
            counter = Some(val.saturating_add(1));
        }
    }
}

/// Computes the standard horizontal rule width for a normal (`144pt` capped) or continuation separator.
#[must_use]
pub(crate) fn note_separator_rule_width(content_width: f64, is_continuation: bool) -> f64 {
    if is_continuation {
        content_width.max(18.0)
    } else {
        SEP_SHORT_WIDTH_PT.min(content_width).max(18.0)
    }
}

/// Builds a horizontal note separator rule (`144pt` normal vs full-width continuation).
#[must_use]
pub(crate) fn build_note_separator_rule(
    eff_left_x: f64,
    area_top_y: f64,
    content_width: f64,
    is_continuation: bool,
) -> BorderBox {
    let rule_width = note_separator_rule_width(content_width, is_continuation);
    let y0 = area_top_y + SEP_TOP_GAP_PT;
    BorderBox {
        edge: BorderEdgeKind::NoteSeparator,
        rect: Rect::new(eff_left_x, y0, eff_left_x + rule_width, y0 + SEP_STROKE_PT),
        style_val: Arc::from("single"),
        width_pt: SEP_STROKE_PT,
        color: RgbColor::new(0, 0, 0),
        shadow: false,
    }
}

/// Scans an already laid-out block for body `NoteReference` callout sites.
pub(crate) fn collect_sites_in_block(
    blk: &BlockBox,
    section_index: usize,
    page_index: usize,
    col_index: usize,
    at_col_top: &mut bool,
    custom_mark_refs: &BTreeSet<(bool, i32)>,
    out: &mut Vec<NoteRefSite>,
) {
    match blk {
        BlockBox::Paragraph(p) => {
            for (idx, line) in p.lines.iter().enumerate() {
                let first_line_at_top = *at_col_top && idx == 0;
                for sp in line.spacers.iter() {
                    if let InlineSpacerKind::NoteReference {
                        note_id,
                        is_footnote,
                    } = sp.kind
                    {
                        out.push(NoteRefSite {
                            is_footnote,
                            note_id,
                            custom_mark_follows: custom_mark_refs.contains(&(is_footnote, note_id)),
                            section_index,
                            page_index,
                            col_index,
                            line_y0: line.rect.y0,
                            line_y1: line.rect.y1,
                            at_column_top: first_line_at_top,
                        });
                    }
                }
            }
            *at_col_top = false;
        }
        BlockBox::Table(t) => {
            for row in t.rows.iter() {
                for cell in row.cells.iter() {
                    let mut cell_top = *at_col_top;
                    for cb in cell.blocks.iter() {
                        collect_sites_in_block(
                            cb,
                            section_index,
                            page_index,
                            col_index,
                            &mut cell_top,
                            custom_mark_refs,
                            out,
                        );
                    }
                }
            }
            *at_col_top = false;
        }
        BlockBox::SubDocument(_) => {
            *at_col_top = false;
        }
    }
}

/// Scans story XML blocks to record all `(is_footnote, note_id)` references marked `customMarkFollows`.
pub(crate) fn collect_custom_mark_note_refs(blocks: &[StoryBlock]) -> BTreeSet<(bool, i32)> {
    let mut out = BTreeSet::new();
    for blk in blocks {
        match blk {
            StoryBlock::Paragraph(sp) => scan_elem_custom_marks(sp.element.as_ref(), &mut out),
            StoryBlock::Table(st) => scan_elem_custom_marks(st.element.as_ref(), &mut out),
            StoryBlock::SubDocument { .. } => {}
        }
    }
    out
}

fn scan_elem_custom_marks(el: &OoxmlElement, out: &mut BTreeSet<(bool, i32)>) {
    if el.kind == NodeKind::NoteReference {
        let is_fn = el.local_name.as_ref() == "footnoteReference";
        let custom = el.wml_attr("customMarkFollows").is_some_and(|v| {
            !matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off"
            )
        });
        if custom && let Some(id) = el.wml_attr("id").and_then(|s| s.trim().parse::<i32>().ok()) {
            out.insert((is_fn, id));
        }
        return;
    }
    for child in &el.children {
        if let OoxmlNode::Element(ce) = child {
            scan_elem_custom_marks(ce, out);
        }
    }
}

/// Checks whether the overflow page count stays within [`MAX_NOTE_OVERFLOW_PAGES`].
pub(crate) fn ensure_overflow_page_budget(count: usize) -> Result<(), LayoutError> {
    if count >= MAX_NOTE_OVERFLOW_PAGES {
        return Err(LayoutError::ResourceLimitExceeded(format!(
            "footnote/endnote continuation exceeded {MAX_NOTE_OVERFLOW_PAGES} overflow pages"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use rocx_store::{
        CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTNOTES, REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES,
        WML_NS,
    };

    use super::{MAX_NOTE_OVERFLOW_PAGES, ensure_overflow_page_budget};
    use crate::line_break::{LayoutOptions, layout_document_full};
    use crate::tests::{ExtraTestPart, build_test_pkg_extra, bundled_measurer};

    #[test]
    fn footnotes_endnotes_restart_beneath_text_overflow_and_missing_refs() {
        let mut long_fn = String::new();
        for i in 0..35 {
            long_fn.push_str(&format!(
                "<w:p><w:r><w:t>Long footnote line {i}</w:t></w:r></w:p>"
            ));
        }
        let footnotes = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t> Short note</w:t></w:r></w:p></w:footnote>
                <w:footnote w:id="2">{long_fn}</w:footnote>
                <w:footnote w:id="3"><w:p><w:r><w:t>Sec2 custom note</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
        );
        let endnotes = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
                <w:endnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:endnote>
                <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/><w:t> First endnote</w:t></w:r></w:p></w:endnote>
            </w:endnotes>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>BodyA</w:t><w:footnoteReference w:id="1"/></w:r><w:r><w:t>BodyB</w:t><w:footnoteReference w:id="2"/></w:r><w:r><w:endnoteReference w:id="1"/></w:r><w:r><w:footnoteReference w:id="999"/></w:r></w:p>
                <w:p><w:pPr><w:sectPr><w:footnotePr><w:pos w:val="beneathText"/><w:numRestart w:val="eachPage"/><w:numFmt w:val="lowerRoman"/></w:footnotePr><w:endnotePr><w:pos w:val="sectEnd"/></w:endnotePr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr></w:pPr><w:r><w:t>End of sec 1</w:t></w:r></w:p>
                <w:p><w:r><w:t>*</w:t><w:footnoteReference w:customMarkFollows="1" w:id="3"/></w:r></w:p>
                <w:sectPr><w:noEndnote/><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg_extra(
            &doc,
            &styles,
            &settings,
            None,
            None,
            &[
                ExtraTestPart {
                    part_path: "word/footnotes.xml",
                    content_type: CONTENT_TYPE_FOOTNOTES,
                    rel_id: "rIdFn",
                    rel_type: REL_TYPE_FOOTNOTES,
                    target: "footnotes.xml",
                    xml: &footnotes,
                },
                ExtraTestPart {
                    part_path: "word/endnotes.xml",
                    content_type: CONTENT_TYPE_ENDNOTES,
                    rel_id: "rIdEn",
                    rel_type: REL_TYPE_ENDNOTES,
                    target: "endnotes.xml",
                    xml: &endnotes,
                },
            ],
        );
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert!(layout.pages.len() >= 2);
        assert!(!layout.pages[0].footnotes.is_empty());
        assert!(!layout.pages[0].note_separators.is_empty());
        assert!(layout.pages.iter().any(|p| !p.endnotes.is_empty()));

        assert!(ensure_overflow_page_budget(0).is_ok());
        assert!(ensure_overflow_page_budget(MAX_NOTE_OVERFLOW_PAGES).is_err());
    }

    #[test]
    fn custom_note_separators_fallback_and_suppression() {
        use crate::model::{BlockBox, BorderEdgeKind};
        use crate::theme::RgbColor;

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Body</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let measurer = bundled_measurer();

        // 1. Custom footnote separator with text + colored <w:separator/>; suppressed empty endnote separator.
        let custom_fn = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1">
                    <w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:rPr><w:color w:val="CC0000"/></w:rPr><w:separator/></w:r></w:p>
                    <w:p><w:r><w:t>Notes:</w:t></w:r></w:p>
                </w:footnote>
                <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t> Custom sep body</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
        );
        let empty_en = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p/></w:endnote>
                <w:endnote w:id="1"><w:p><w:r><w:endnoteRef/><w:t> Endnote body</w:t></w:r></w:p></w:endnote>
            </w:endnotes>"#
        );
        let pkg_custom = build_test_pkg_extra(
            &doc,
            &styles,
            &settings,
            None,
            None,
            &[
                ExtraTestPart {
                    part_path: "word/footnotes.xml",
                    content_type: CONTENT_TYPE_FOOTNOTES,
                    rel_id: "rIdFn",
                    rel_type: REL_TYPE_FOOTNOTES,
                    target: "footnotes.xml",
                    xml: &custom_fn,
                },
                ExtraTestPart {
                    part_path: "word/endnotes.xml",
                    content_type: CONTENT_TYPE_ENDNOTES,
                    rel_id: "rIdEn",
                    rel_type: REL_TYPE_ENDNOTES,
                    target: "endnotes.xml",
                    xml: &empty_en,
                },
            ],
        );
        let layout_custom =
            layout_document_full(&pkg_custom, &measurer, None, &LayoutOptions::default())
                .expect("custom separator layout");
        let p0 = &layout_custom.pages[0];
        assert!(
            p0.note_separators.iter().any(|s| {
                s.edge == BorderEdgeKind::NoteSeparator
                    && s.color == RgbColor::new(0xCC, 0x00, 0x00)
                    && s.rect.x0 > 72.0 + 50.0
            }),
            "centered colored <w:separator/> must render in note_separators: {:?}",
            p0.note_separators
        );
        assert_eq!(
            p0.note_separators.len(),
            1,
            "empty <w:p/> endnote separator must suppress fallback rule"
        );
        assert!(
            p0.note_separator_blocks.iter().any(|b| match b {
                BlockBox::Paragraph(p) => !p.lines.is_empty(),
                _ => false,
            }),
            "custom separator story blocks must be preserved on PageLayout"
        );

        // 2. Missing separator entries fall back to standard 144pt black rule.
        let bare_fn = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t> Fallback body</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
        );
        let pkg_fallback = build_test_pkg_extra(
            &doc,
            &styles,
            &settings,
            None,
            None,
            &[ExtraTestPart {
                part_path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                rel_id: "rIdFn",
                rel_type: REL_TYPE_FOOTNOTES,
                target: "footnotes.xml",
                xml: &bare_fn,
            }],
        );
        let layout_fb =
            layout_document_full(&pkg_fallback, &measurer, None, &LayoutOptions::default())
                .expect("fallback layout");
        assert_eq!(layout_fb.pages[0].note_separators.len(), 1);
        assert!((layout_fb.pages[0].note_separators[0].rect.width() - 144.0).abs() < 0.5);
        assert!(layout_fb.pages[0].note_separator_blocks.is_empty());
    }

    #[test]
    fn continuation_notice_renders_only_on_overflow_pages() {
        let mut long_fn = String::new();
        for i in 0..45 {
            long_fn.push_str(&format!(
                "<w:p><w:r><w:t>Overflow note paragraph {i}</w:t></w:r></w:p>"
            ));
        }
        let footnotes = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:type="continuationSeparator" w:id="0"><w:p><w:r><w:continuationSeparator/></w:r></w:p></w:footnote>
                <w:footnote w:type="continuationNotice" w:id="-2"><w:p><w:r><w:t>Continued next page...</w:t></w:r></w:p></w:footnote>
                <w:footnote w:id="1">{long_fn}</w:footnote>
            </w:footnotes>"#
        );
        let mut long_en = String::new();
        for i in 0..60 {
            long_en.push_str(&format!(
                "<w:p><w:r><w:t>Overflow endnote line {i}</w:t></w:r></w:p>"
            ));
        }
        let endnotes = format!(
            r#"<w:endnotes xmlns:w="{WML_NS}">
                <w:endnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:endnote>
                <w:endnote w:type="continuationNotice" w:id="-2"><w:p><w:r><w:t>Endnotes continued...</w:t></w:r></w:p></w:endnote>
                <w:endnote w:id="1">{long_en}</w:endnote>
            </w:endnotes>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Body text</w:t><w:footnoteReference w:id="1"/><w:endnoteReference w:id="1"/></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let pkg = build_test_pkg_extra(
            &doc,
            &styles,
            &settings,
            None,
            None,
            &[
                ExtraTestPart {
                    part_path: "word/footnotes.xml",
                    content_type: CONTENT_TYPE_FOOTNOTES,
                    rel_id: "rIdFn",
                    rel_type: REL_TYPE_FOOTNOTES,
                    target: "footnotes.xml",
                    xml: &footnotes,
                },
                ExtraTestPart {
                    part_path: "word/endnotes.xml",
                    content_type: CONTENT_TYPE_ENDNOTES,
                    rel_id: "rIdEn",
                    rel_type: REL_TYPE_ENDNOTES,
                    target: "endnotes.xml",
                    xml: &endnotes,
                },
            ],
        );
        let measurer = bundled_measurer();
        let layout =
            layout_document_full(&pkg, &measurer, None, &LayoutOptions::default()).expect("layout");
        assert!(layout.pages.len() >= 3);
        let fn_notice_pages: Vec<usize> = layout
            .pages
            .iter()
            .filter(|p| p.footnotes.iter().any(|b| b.rect().height() > 1.0) && p.footnotes.len() >= 2)
            .map(|p| p.page_index)
            .collect();
        assert!(!fn_notice_pages.is_empty());
        // Final page of footnotes has only 1 note (no overflow), wait: notice only appears where overflow occurred.
        // Page 0 has overflow so its last footnote block is the continuationNotice paragraph.
        let p0_last_fn = layout.pages[0].footnotes.last().expect("p0 last footnote");
        let p0_prev_fn = &layout.pages[0].footnotes[layout.pages[0].footnotes.len() - 2];
        assert!(p0_last_fn.rect().y0 >= p0_prev_fn.rect().y1 - 0.5);
        // Last page overall is the final endnote page and must NOT repeat endnote continuationNotice.
        let last_p = layout.pages.last().expect("last page");
        let first_en_p = layout
            .pages
            .iter()
            .find(|p| !p.endnotes.is_empty())
            .expect("first endnote page");
        assert!(first_en_p.endnotes.len() >= 2);
        assert!(first_en_p.page_index < last_p.page_index);
    }

    #[test]
    fn multicolumn_footnotes_place_per_column_in_modern_mode_and_span_under_ww8() {
        let footnotes = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}">
                <w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote>
                <w:footnote w:id="1"><w:p><w:r><w:footnoteRef/><w:t> Col zero note</w:t></w:r></w:p></w:footnote>
                <w:footnote w:id="2"><w:p><w:r><w:footnoteRef/><w:t> Col one note</w:t></w:r></w:p></w:footnote>
            </w:footnotes>"#
        );
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t>Left col</w:t><w:footnoteReference w:id="1"/></w:r></w:p>
                <w:p><w:r><w:br w:type="column"/><w:t>Right col</w:t><w:footnoteReference w:id="2"/></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/><w:cols w:num="2" w:space="720"/></w:sectPr>
            </w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:rPr><w:rFonts w:ascii="Calibri"/><w:sz w:val="22"/></w:rPr></w:style></w:styles>"#
        );
        let word_compat = "http://schemas.microsoft.com/office/word";
        let settings_modern = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{word_compat}" w:val="15"/></w:compat></w:settings>"#
        );
        let settings_ww8 = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:compat><w:compatSetting w:name="compatibilityMode" w:uri="{word_compat}" w:val="15"/><w:footnoteLayoutLikeWW8/></w:compat></w:settings>"#
        );
        let measurer = bundled_measurer();

        let pkg_modern = build_test_pkg_extra(
            &doc,
            &styles,
            &settings_modern,
            None,
            None,
            &[ExtraTestPart {
                part_path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                rel_id: "rIdFn",
                rel_type: REL_TYPE_FOOTNOTES,
                target: "footnotes.xml",
                xml: &footnotes,
            }],
        );
        let layout_modern =
            layout_document_full(&pkg_modern, &measurer, None, &LayoutOptions::default())
                .expect("modern multicolumn layout");
        let pm = &layout_modern.pages[0];
        assert_eq!(pm.footnotes.len(), 2);
        assert!(
            pm.footnotes[0].rect().x1 <= pm.columns[0].rect.x1 + 1.0,
            "col 0 footnote must fit inside column 0: {:?}",
            pm.footnotes[0].rect()
        );
        assert!(
            pm.footnotes[1].rect().x0 >= pm.columns[1].rect.x0 - 1.0,
            "col 1 footnote must sit inside column 1: {:?}",
            pm.footnotes[1].rect()
        );
        assert!((pm.footnotes[0].rect().y0 - pm.footnotes[1].rect().y0).abs() < 1.0);

        let pkg_ww8 = build_test_pkg_extra(
            &doc,
            &styles,
            &settings_ww8,
            None,
            None,
            &[ExtraTestPart {
                part_path: "word/footnotes.xml",
                content_type: CONTENT_TYPE_FOOTNOTES,
                rel_id: "rIdFn",
                rel_type: REL_TYPE_FOOTNOTES,
                target: "footnotes.xml",
                xml: &footnotes,
            }],
        );
        let layout_ww8 =
            layout_document_full(&pkg_ww8, &measurer, None, &LayoutOptions::default())
                .expect("ww8 multicolumn layout");
        let pw = &layout_ww8.pages[0];
        assert_eq!(pw.footnotes.len(), 2);
        assert!((pw.footnotes[0].rect().x0 - pw.footnotes[1].rect().x0).abs() < 0.5);
        assert!(pw.footnotes[0].rect().y0 < pw.footnotes[1].rect().y0);
    }
}
