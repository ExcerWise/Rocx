//! Text, break, split/join, block deletion, and story replacement operations.

use std::sync::Arc;

use rocx_contracts::{NodeId, PartId};

use crate::errors::StoreRejection;
use crate::namespaces::XmlNamespace;
use crate::ops::sdt::{
    ancestor_data_bound_sdt_resolvable, sdt_binding_is_resolvable, sync_bound_sdts_for_paragraph,
};
use crate::ops::{
    AppliedOpSummary, ImpactClass, TreeDocOp, WmlBuilder, ancestor_sdt_lock,
    clone_ppr_without_sect_pr, clone_subtree_fresh_ids, collect_subtree_ids,
    commit_part_to_package, find_element_indexed, find_ppr, find_rpr, is_ppr, is_rpr,
    ppr_has_revision_markup, replace_element_in_part, sdt_own_lock_state, subtree_has_locked_sdt,
    subtree_has_revision_markup, validate_non_empty_xml,
};
use crate::package::OoxmlPackage;
use crate::revision_view::paragraph_touches_revision_span;
use crate::tree::{NodeIdAllocator, NodeKind, OoxmlElement, OoxmlNode, OoxmlPart, PartIndex};
use crate::xml_util::is_valid_xml_text;

const MAX_INLINE_DEPTH: usize = 32;

mod atom_children;
pub(crate) use self::atom_children::{
    check_inline_range_not_locked, elem_utf16_len, is_run_like, is_skipped_inline,
    is_transparent_inline_wrapper, require_paragraph_editable,
    require_paragraph_editable_with_revisions, sdt_content_index, update_field_depth_for_run,
    validate_inline_plain_text,
};
use self::atom_children::{
    concat_text_children, insert_atom_into_children, is_unit_atom,
    require_paragraph_editable_in_pkg,
};
pub use self::atom_children::{
    is_inline_unit_atom, paragraph_utf16_len, utf16_offset_to_byte_offset,
};

mod split;
use self::split::{apply_delete_text, apply_insert_atom, apply_split_paragraph};
pub(crate) use self::split::{
    delete_range_from_children, split_container_at_mode, split_inline_sdt_mode,
    split_paragraph_runs_at, split_paragraph_runs_at_tracked, split_run_node,
};

mod nodes_children;

pub(crate) use self::nodes_children::{
    apply_text_op, check_block_subtree_removable, contains_section_mark,
    insert_inline_nodes_at_offset, is_story_root_elem, merge_joined_ppr,
};

#[derive(Clone)]
enum InlineAtomInsert<'a> {
    Text(&'a str),
    Tab,
    HardBreak,
    PageBreak,
}

impl InlineAtomInsert<'_> {
    fn build_run_children(
        &self,
        builder: &WmlBuilder,
        alloc: &mut NodeIdAllocator,
    ) -> Arc<OoxmlElement> {
        match self {
            Self::Text(s) => builder.text_elem(alloc, s),
            Self::Tab => builder.elem(alloc.alloc(), NodeKind::Tab, "tab", Vec::new(), Vec::new()),
            Self::HardBreak => builder.elem(
                alloc.alloc(),
                NodeKind::HardBreak,
                "br",
                Vec::new(),
                Vec::new(),
            ),
            Self::PageBreak => builder.elem(
                alloc.alloc(),
                NodeKind::HardBreak,
                "br",
                vec![builder.attr("type", "page")],
                Vec::new(),
            ),
        }
    }
}

type SplitPair = (Option<Arc<OoxmlElement>>, Option<Arc<OoxmlElement>>);

#[derive(Debug, Clone, Copy)]
pub(crate) struct InlineInsertOptions {
    pub allow_inside_hyperlink: bool,
    pub allow_inside_sdt: bool,
}

#[cfg(test)]
mod tests;
