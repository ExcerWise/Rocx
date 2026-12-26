use rocx_contracts::{MAX_ZOTERO_CITATIONS_PER_DOC, MAX_ZOTERO_FIELD_JSON_BYTES, NodeId, PartId};

use super::{
    ScannedZoteroBibliography, ScannedZoteroCitation, parse_zotero_bibl_instruction,
    parse_zotero_citation_instruction,
};
use crate::opc::{REL_TYPE_ENDNOTES, REL_TYPE_FOOTNOTES};
use crate::opc_names::resolve_internal_target;
use crate::ops::fields::{
    NodeKind, OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlPart, PartIndex, find_element_indexed,
    is_run_like, sdt_content_index,
};
use crate::ops::text::elem_utf16_len;
use crate::store::{NoteKind, StoryScope};

const MAX_SCAN_INSTR_BYTES: usize = MAX_ZOTERO_FIELD_JSON_BYTES + 128;

#[derive(Default)]
struct FieldScanState {
    depth: usize,
    begin_id: Option<NodeId>,
    start_meta: usize,
    instr: String,
    seen_sep: bool,
    capped: bool,
}

impl FieldScanState {
    fn push_instr_from_elem(&mut self, elem: &OoxmlElement) {
        if self.depth != 1 || self.seen_sep || self.capped {
            return;
        }

        for t in &elem.children {
            if let Some(txt) = t.as_text() {
                if self.instr.len().saturating_add(txt.value.len()) > MAX_SCAN_INSTR_BYTES {
                    self.capped = true;
                    return;
                }
                self.instr.push_str(&txt.value);
            }
        }
    }

    fn step_fld_char(&mut self, elem: &OoxmlElement, meta: usize) -> Option<(NodeId, usize)> {
        match elem.wml_attr("fldCharType") {
            Some("begin") => {
                self.depth += 1;

                if self.depth == 1 {
                    self.begin_id = Some(elem.id);
                    self.start_meta = meta;
                    self.instr.clear();
                    self.seen_sep = false;
                    self.capped = false;
                }
                None
            }
            Some("separate") if self.depth == 1 => {
                self.seen_sep = true;
                None
            }
            Some("end") => {
                let completed = if self.depth == 1 {
                    self.begin_id.take().map(|bid| (bid, self.start_meta))
                } else {
                    None
                };
                self.depth = self.depth.saturating_sub(1);
                completed
            }
            _ => None,
        }
    }
}

fn is_fld_char(el: &OoxmlElement) -> bool {
    el.kind == NodeKind::FldChar || el.is_wml("fldChar")
}

fn is_instr_text(el: &OoxmlElement) -> bool {
    el.kind == NodeKind::InstrText || el.is_wml("instrText")
}

fn is_deleted_revision(el: &OoxmlElement) -> bool {
    el.is_wml("del")
        || el.is_wml("moveFrom")
        || matches!(
            el.kind,
            NodeKind::RevisionDelete | NodeKind::RevisionMoveFrom
        )
}

fn scan_run_citations(
    run: &OoxmlElement,
    story: &StoryScope,
    part_id: &PartId,
    para_id: NodeId,
    state: &mut FieldScanState,
    out: &mut Vec<ScannedZoteroCitation>,
) {
    for ch in &run.children {
        let Some(ce) = ch.as_element() else {
            continue;
        };

        if is_fld_char(ce) {
            if let Some((begin_id, _)) = state.step_fld_char(ce, 0)
                && !state.capped
                && let Some(cluster) = parse_zotero_citation_instruction(&state.instr)
            {
                out.push(ScannedZoteroCitation {
                    story: story.clone(),
                    part_id: part_id.clone(),
                    paragraph_id: para_id,
                    begin_fld_char_id: begin_id,
                    cluster,
                });
            }
        } else if is_instr_text(ce) {
            state.push_instr_from_elem(ce);
        }
    }
}

fn collect_citations_in_para(
    para: &OoxmlElement,
    story: &StoryScope,
    part_id: &PartId,
    out: &mut Vec<ScannedZoteroCitation>,
) {
    let mut state = FieldScanState::default();

    for ch in &para.children {
        let Some(ce) = ch.as_element() else {
            continue;
        };

        if is_run_like(ce) {
            scan_run_citations(ce, story, part_id, para.id, &mut state, out);
        } else if ce.kind == NodeKind::Hyperlink || ce.kind == NodeKind::ContentControl {
            for inner in &ce.children {
                if let Some(ie) = inner.as_element()
                    && is_run_like(ie)
                {
                    scan_run_citations(ie, story, part_id, para.id, &mut state, out);
                }
            }
        }
    }
}

fn collect_citations_in_elem(
    elem: &OoxmlElement,
    story: &StoryScope,
    part_id: &PartId,
    out: &mut Vec<ScannedZoteroCitation>,
) {
    if out.len() >= MAX_ZOTERO_CITATIONS_PER_DOC || is_deleted_revision(elem) {
        return;
    }

    if elem.kind == NodeKind::Paragraph {
        collect_citations_in_para(elem, story, part_id, out);
        return;
    }

    for ch in &elem.children {
        if let Some(ce) = ch.as_element() {
            collect_citations_in_elem(ce, story, part_id, out);
        }
    }
}

/// Scans `main_part`, footnotes, and endnotes in reading order for all `ADDIN ZOTERO_ITEM` fields.
#[must_use]
pub fn scan_zotero_citations(pkg: &OoxmlPackage) -> Vec<ScannedZoteroCitation> {
    let mut out = Vec::new();
    let main_id = pkg.main_part_id();

    collect_citations_in_elem(&pkg.main_part().root, &StoryScope::Body, main_id, &mut out);

    for (rel_type, note_kind) in [
        (REL_TYPE_FOOTNOTES, NoteKind::Footnote),
        (REL_TYPE_ENDNOTES, NoteKind::Endnote),
    ] {
        for rel in pkg.relationships().for_owner(Some(main_id)) {
            if rel.rel_type == rel_type
                && let Ok(pid) = resolve_internal_target(Some(main_id), &rel.raw_target)
                && let Some(part) = pkg.part(&pid)
            {
                collect_citations_in_elem(
                    &part.root,
                    &StoryScope::NotesPart { note_kind },
                    &pid,
                    &mut out,
                );
            }
        }
    }

    out
}

/// Finds the `ADDIN ZOTERO_ITEM` citation enclosing UTF-16 `offset` in `paragraph_id`, if any.
#[must_use]
pub fn find_zotero_citation_at_cursor(
    part: &OoxmlPart,
    index: &PartIndex,
    paragraph_id: NodeId,
    utf16_offset: usize,
) -> Option<(NodeId, rocx_contracts::ZoteroCitationCluster)> {
    let para = find_element_indexed(part, index, paragraph_id)?;
    let mut cursor = 0usize;
    let mut state = FieldScanState::default();

    for ch in &para.children {
        let Some(ce) = ch.as_element() else {
            continue;
        };
        let node_len = elem_utf16_len(ce);

        if is_run_like(ce) {
            for rc in &ce.children {
                let Some(re) = rc.as_element() else {
                    continue;
                };

                if is_fld_char(re) {
                    if let Some((bid, start_cursor)) = state.step_fld_char(re, cursor)
                        && !state.capped
                        && utf16_offset >= start_cursor
                        && utf16_offset <= cursor + node_len
                        && let Some(cluster) = parse_zotero_citation_instruction(&state.instr)
                    {
                        return Some((bid, cluster));
                    }
                } else if is_instr_text(re) {
                    state.push_instr_from_elem(re);
                }
            }
        }

        cursor += node_len;
    }

    None
}

fn scan_bib_para(
    para: &OoxmlElement,
    container_id: NodeId,
    sdt_id: Option<NodeId>,
    idx: usize,
    state: &mut FieldScanState,
    out: &mut Vec<ScannedZoteroBibliography>,
) {
    for ch in &para.children {
        let Some(run) = ch.as_element() else {
            continue;
        };

        if !is_run_like(run) {
            continue;
        }

        for rc in &run.children {
            let Some(re) = rc.as_element() else {
                continue;
            };

            if is_fld_char(re) {
                if let Some((begin_id, start_idx)) = state.step_fld_char(re, idx)
                    && !state.capped
                    && let Some(options) = parse_zotero_bibl_instruction(&state.instr)
                {
                    out.push(ScannedZoteroBibliography {
                        begin_fld_char_id: begin_id,
                        sdt_id,
                        container_id,
                        start_para_idx: start_idx,
                        end_para_idx: idx,
                        options,
                    });
                }
            } else if is_instr_text(re) {
                state.push_instr_from_elem(re);
            }
        }
    }
}

fn scan_container_bibliographies(
    container: &OoxmlElement,
    sdt_id: Option<NodeId>,
    out: &mut Vec<ScannedZoteroBibliography>,
) {
    let mut state = FieldScanState::default();

    for (idx, node) in container.children.iter().enumerate() {
        let Some(el) = node.as_element() else {
            continue;
        };

        if el.kind == NodeKind::ContentControl {
            if let Some(cidx) = sdt_content_index(el)
                && let Some(content) = el.children[cidx].as_element()
            {
                scan_container_bibliographies(content, Some(el.id), out);
            }
            continue;
        }

        if el.kind == NodeKind::Paragraph {
            scan_bib_para(el, container.id, sdt_id, idx, &mut state, out);
        }
    }
}

/// Scans `word/document.xml` body (and SDT contents) for bare or SDT-wrapped `ADDIN ZOTERO_BIBL` spans.
#[must_use]
pub fn scan_zotero_bibliographies(pkg: &OoxmlPackage) -> Vec<ScannedZoteroBibliography> {
    let mut out = Vec::new();
    let Some(body) = pkg
        .main_part()
        .root
        .children
        .iter()
        .filter_map(OoxmlNode::as_element)
        .find(|el| el.is_wml("body"))
    else {
        return out;
    };

    scan_container_bibliographies(body, None, &mut out);
    out
}
