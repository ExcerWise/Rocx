//! Policy-enforced tracked authoring coordinator over [`TreePackageStore`].

use rocx_contracts::{AuthorIdentity, NodeId, PartId};
use rocx_store::{
    DocumentProtectionEdit, NoteKind, OoxmlPackage, OoxmlProperty, REL_TYPE_COMMENTS,
    REL_TYPE_ENDNOTES, REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, StoreRejection,
    StoryScope, TargetMode, TrackedTableCellPropertiesSpec, TrackedTablePropertiesSpec,
    TrackedTableRowPropertiesSpec, TransactionOptions, TreeDocOp, TreePackageStore,
    allocate_next_revision_id, is_valid_xml_text, ops::find_element_in_part, part_name_key,
    project_final_paragraph_text, read_document_protection, read_tracking_settings,
};
use serde::{Deserialize, Serialize};

use crate::error::ReviewError;
use crate::limits::MAX_AUTHOR_NAME_BYTES;
use crate::time::current_utc_iso8601;

/// Reviewer identity and optional deterministic timestamp for authoring revisions and comments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedAuthoringConfig {
    /// Validated reviewer identity (`author` and `initials`).
    pub author: AuthorIdentity,
    /// Optional explicit ISO-8601 UTC timestamp overriding the system clock.
    pub date_override: Option<String>,
}

/// Coordinates revision-tracked and direct authoring operations across package stories.
#[derive(Debug, Clone, Copy, Default)]
pub struct TrackedAuthoringEngine;

/// Range coordinates and optional move identifier for [`TrackedAuthoringEngine::move_range`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedMoveSpec {
    /// Source paragraph [`NodeId`].
    pub source_paragraph_id: NodeId,
    /// Inclusive UTF-16 start offset in `source_paragraph_id`.
    pub source_start: usize,
    /// Exclusive UTF-16 end offset in `source_paragraph_id`.
    pub source_end: usize,
    /// Destination paragraph [`NodeId`] (may equal `source_paragraph_id`).
    pub target_paragraph_id: NodeId,
    /// Destination UTF-16 offset in `target_paragraph_id`.
    pub target_offset: usize,
    /// Optional explicit shared `w:name` move identifier (defaults to `move{revision_id}`).
    pub move_name: Option<String>,
}

struct AuthoringContext {
    scope: StoryScope,
    tracked: bool,
    revision_id: i64,
    author: String,
    date: String,
}

pub(crate) fn execute_story_ops<I>(
    store: &mut TreePackageStore,
    scope: StoryScope,
    ops: I,
) -> Result<(), ReviewError>
where
    I: AsRef<[TreeDocOp]>,
{
    store
        .transact_story(scope, ops, TransactionOptions::default())
        .map(|_| ())
        .map_err(|err| match err {
            StoreRejection::DocumentProtected => {
                let prot = read_document_protection(store.package());
                if prot.enforced {
                    ReviewError::ProtectedDocument(prot.edit)
                } else {
                    ReviewError::Rejected(StoreRejection::DocumentProtected)
                }
            }
            other => ReviewError::Rejected(other),
        })
}

pub(crate) fn execute_story_op(
    store: &mut TreePackageStore,
    scope: StoryScope,
    op: TreeDocOp,
) -> Result<(), ReviewError> {
    execute_story_ops(store, scope, [op])
}

pub(crate) fn validate_author_identity(author: &AuthorIdentity) -> Result<(), ReviewError> {
    if author.name.trim().is_empty() || !is_valid_xml_text(&author.name) {
        return Err(ReviewError::InvalidInput(
            "author name must be non-empty valid XML text".to_owned(),
        ));
    }
    if author.name.len() > MAX_AUTHOR_NAME_BYTES {
        return Err(ReviewError::ResourceLimitExceeded(format!(
            "author name exceeds {MAX_AUTHOR_NAME_BYTES} UTF-8 bytes"
        )));
    }
    if !is_valid_xml_text(&author.initials) {
        return Err(ReviewError::InvalidInput(
            "author initials must contain valid XML text".to_owned(),
        ));
    }
    if author.initials.len() > MAX_AUTHOR_NAME_BYTES {
        return Err(ReviewError::ResourceLimitExceeded(format!(
            "author initials exceed {MAX_AUTHOR_NAME_BYTES} UTF-8 bytes"
        )));
    }
    Ok(())
}

pub(crate) fn resolve_timestamp(date_override: Option<&str>) -> Result<String, ReviewError> {
    match date_override {
        Some(raw) => {
            if raw.trim().is_empty() || !is_valid_xml_text(raw) {
                return Err(ReviewError::InvalidInput(
                    "date_override must be non-empty valid XML text".to_owned(),
                ));
            }
            Ok(raw.to_owned())
        }
        None => Ok(current_utc_iso8601()),
    }
}

pub(crate) fn story_scope_for_part(
    pkg: &OoxmlPackage,
    story: &PartId,
) -> Result<StoryScope, ReviewError> {
    let target_key = part_name_key(story.as_str());
    let main_id = pkg.main_part_id();
    if target_key == part_name_key(main_id.as_str()) {
        return Ok(StoryScope::Body);
    }
    if pkg.part(story).is_none() {
        return Err(ReviewError::Rejected(StoreRejection::NodeNotFound));
    }
    for rel in pkg.relationships().for_owner(Some(main_id)) {
        let Some(target) = rel.resolved_target.as_ref() else {
            continue;
        };
        if rel.target_mode != TargetMode::Internal || part_name_key(target.as_str()) != target_key {
            continue;
        }
        match rel.rel_type.as_str() {
            REL_TYPE_HEADER | REL_TYPE_FOOTER => {
                return Ok(StoryScope::HeaderFooter {
                    rel_id: rel.id.clone(),
                });
            }
            REL_TYPE_FOOTNOTES => {
                return Ok(StoryScope::NotesPart {
                    note_kind: NoteKind::Footnote,
                });
            }
            REL_TYPE_ENDNOTES => {
                return Ok(StoryScope::NotesPart {
                    note_kind: NoteKind::Endnote,
                });
            }
            REL_TYPE_COMMENTS => {
                return Ok(StoryScope::Comments);
            }
            _ => {}
        }
    }
    match target_key.as_str() {
        "word/footnotes.xml" => Ok(StoryScope::NotesPart {
            note_kind: NoteKind::Footnote,
        }),
        "word/endnotes.xml" => Ok(StoryScope::NotesPart {
            note_kind: NoteKind::Endnote,
        }),
        "word/comments.xml" => Ok(StoryScope::Comments),
        _ => Err(ReviewError::InvalidInput(format!(
            "unsupported story part `{}`",
            story.as_str()
        ))),
    }
}

fn check_authoring_protection(pkg: &OoxmlPackage, scope: &StoryScope) -> Result<bool, ReviewError> {
    let prot = read_document_protection(pkg);
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::ReadOnly => {
                return Err(ReviewError::ProtectedDocument(prot.edit));
            }
            DocumentProtectionEdit::Comments if *scope != StoryScope::Comments => {
                return Err(ReviewError::ProtectedDocument(prot.edit));
            }
            DocumentProtectionEdit::Comments => {}
            DocumentProtectionEdit::TrackedChanges => return Ok(true),
            DocumentProtectionEdit::Forms | DocumentProtectionEdit::None => {}
        }
    }
    Ok(read_tracking_settings(pkg).track_revisions)
}

fn prepare_authoring_context(
    pkg: &OoxmlPackage,
    story: &PartId,
    cfg: &TrackedAuthoringConfig,
) -> Result<AuthoringContext, ReviewError> {
    validate_author_identity(&cfg.author)?;
    let scope = story_scope_for_part(pkg, story)?;
    let tracked = check_authoring_protection(pkg, &scope)?;
    let date = resolve_timestamp(cfg.date_override.as_deref())?;
    let revision_id = if tracked {
        allocate_next_revision_id(pkg)?
    } else {
        0
    };
    Ok(AuthoringContext {
        scope,
        tracked,
        revision_id,
        author: cfg.author.name.clone(),
        date,
    })
}

impl TrackedAuthoringEngine {
    /// Enables or disables `<w:trackRevisions/>` in `word/settings.xml`.
    pub fn set_track_revisions(
        store: &mut TreePackageStore,
        enabled: bool,
    ) -> Result<(), ReviewError> {
        let prot = read_document_protection(store.package());
        if prot.enforced {
            match prot.edit {
                DocumentProtectionEdit::ReadOnly | DocumentProtectionEdit::Comments => {
                    return Err(ReviewError::ProtectedDocument(prot.edit));
                }
                DocumentProtectionEdit::TrackedChanges if !enabled => {
                    return Err(ReviewError::ProtectedDocument(prot.edit));
                }
                DocumentProtectionEdit::TrackedChanges
                | DocumentProtectionEdit::Forms
                | DocumentProtectionEdit::None => {}
            }
        }
        execute_story_op(
            store,
            StoryScope::Body,
            TreeDocOp::SetTrackRevisions { enabled },
        )
    }

    /// Inserts plain UTF-8 `text` at UTF-16 `offset` within `paragraph_id` in `story`.
    pub fn insert_text(
        store: &mut TreePackageStore,
        story: &PartId,
        paragraph_id: NodeId,
        offset: usize,
        text: &str,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::InsertTrackedText {
                paragraph_id,
                offset,
                text: text.to_owned(),
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::InsertText {
                paragraph_id,
                offset,
                text: text.to_owned(),
            }
        };
        execute_story_op(store, ctx.scope, op)
    }

    /// Deletes UTF-16 range `[start, end)` within `paragraph_id` in `story`.
    pub fn delete_range(
        store: &mut TreePackageStore,
        story: &PartId,
        paragraph_id: NodeId,
        start: usize,
        end: usize,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::DeleteTrackedRange {
                paragraph_id,
                start,
                end,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::DeleteText {
                paragraph_id,
                start,
                end,
            }
        };
        execute_story_op(store, ctx.scope, op)
    }

    /// Splits `paragraph_id` in `story` at UTF-16 `offset`.
    pub fn split_paragraph(
        store: &mut TreePackageStore,
        story: &PartId,
        paragraph_id: NodeId,
        offset: usize,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::SplitParagraphTracked {
                paragraph_id,
                offset,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::SplitParagraph {
                paragraph_id,
                offset,
                tail_style_id: None,
            }
        };
        execute_story_op(store, ctx.scope, op)
    }

    /// Joins adjacent sibling paragraphs `first_id` and `second_id` in `story`.
    pub fn join_paragraphs(
        store: &mut TreePackageStore,
        story: &PartId,
        first_id: NodeId,
        second_id: NodeId,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::JoinParagraphsTracked {
                first_paragraph_id: first_id,
                second_paragraph_id: second_id,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::JoinParagraphs {
                first_id,
                second_id,
            }
        };
        execute_story_op(store, ctx.scope, op)
    }

    /// Applies run formatting `props` over UTF-16 `[start, end)` in `paragraph_id` of `story`.
    pub fn set_run_properties(
        store: &mut TreePackageStore,
        story: &PartId,
        paragraph_id: NodeId,
        start: usize,
        end: usize,
        props: Vec<OoxmlProperty>,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::SetRunPropertiesTracked {
                paragraph_id,
                start,
                end,
                properties: props,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::SetRunProperties {
                paragraph_id,
                start,
                end,
                properties: props,
            }
        };
        execute_story_op(store, ctx.scope, op)
    }

    /// Applies paragraph formatting `props` on `paragraph_id` in `story`.
    pub fn set_paragraph_properties(
        store: &mut TreePackageStore,
        story: &PartId,
        paragraph_id: NodeId,
        props: Vec<OoxmlProperty>,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        Self::set_paragraph_properties_with_line_numbers(
            store,
            story,
            paragraph_id,
            props,
            None,
            cfg,
        )
    }

    /// Applies paragraph formatting `props` and optional `suppress_line_numbers` on `paragraph_id` in `story`.
    pub fn set_paragraph_properties_with_line_numbers(
        store: &mut TreePackageStore,
        story: &PartId,
        paragraph_id: NodeId,
        props: Vec<OoxmlProperty>,
        suppress_line_numbers: Option<bool>,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::SetParagraphPropertiesTracked {
                paragraph_id,
                properties: props,
                suppress_line_numbers,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::SetParagraphProperties {
                paragraph_id,
                properties: props,
                suppress_line_numbers,
                suppress_auto_hyphens: None,
            }
        };
        execute_story_op(store, ctx.scope, op)
    }

    /// Moves UTF-16 range `[source_start, source_end)` from `source_paragraph_id` to
    /// `target_offset` in `target_paragraph_id` within `story`.
    pub fn move_range(
        store: &mut TreePackageStore,
        story: &PartId,
        spec: TrackedMoveSpec,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        if ctx.tracked {
            let move_name = match spec.move_name {
                Some(name) if !name.trim().is_empty() && is_valid_xml_text(&name) => name,
                Some(_) => {
                    return Err(ReviewError::InvalidInput(
                        "move_name must be non-empty valid XML text".to_owned(),
                    ));
                }
                None => format!("move{}", ctx.revision_id),
            };
            let op = TreeDocOp::MoveTrackedRange {
                source_paragraph_id: spec.source_paragraph_id,
                source_start: spec.source_start,
                source_end: spec.source_end,
                target_paragraph_id: spec.target_paragraph_id,
                target_offset: spec.target_offset,
                move_name,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            };
            return execute_story_op(store, ctx.scope, op);
        }
        execute_untracked_move(store, story, ctx.scope, spec)
    }

    /// Inserts a table row into `table_id` at `row_index` in `story`.
    pub fn insert_table_row(
        store: &mut TreePackageStore,
        story: &PartId,
        table_id: NodeId,
        row_index: usize,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::InsertTableRowTracked {
                table_id,
                row_index,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::InsertTableRow {
                table_id,
                row_index,
            }
        };
        execute_story_op(store, ctx.scope, op)
    }

    /// Deletes or marks tracked-deleted table row `row_id` in `story`.
    pub fn delete_table_row(
        store: &mut TreePackageStore,
        story: &PartId,
        row_id: NodeId,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::DeleteTableRowTracked {
                row_id,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::DeleteTableRow { row_id }
        };
        execute_story_op(store, ctx.scope, op)
    }

    /// Inserts a tracked table cell (`<w:cellIns/>`) into `row_id` at `cell_index` in `story`.
    pub fn insert_table_cell(
        store: &mut TreePackageStore,
        story: &PartId,
        row_id: NodeId,
        cell_index: usize,
        width_twips: Option<i32>,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        if !ctx.tracked {
            return Err(ReviewError::InvalidInput(
                "table cell insertion requires tracked changes enabled".to_owned(),
            ));
        }
        execute_story_op(
            store,
            ctx.scope,
            TreeDocOp::InsertTableCellTracked {
                row_id,
                cell_index,
                width_twips,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            },
        )
    }

    /// Marks `cell_id` as tracked-deleted (`<w:cellDel/>`) in `story`.
    pub fn delete_table_cell(
        store: &mut TreePackageStore,
        story: &PartId,
        cell_id: NodeId,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        if !ctx.tracked {
            return Err(ReviewError::InvalidInput(
                "table cell deletion requires tracked changes enabled".to_owned(),
            ));
        }
        execute_story_op(
            store,
            ctx.scope,
            TreeDocOp::DeleteTableCellTracked {
                cell_id,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            },
        )
    }

    /// Merges rectangular `cell_ids` in `table_id` within `story`.
    pub fn merge_table_cells(
        store: &mut TreePackageStore,
        story: &PartId,
        table_id: NodeId,
        cell_ids: Vec<NodeId>,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::MergeTableCellsTracked {
                table_id,
                cell_ids,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::MergeTableCells { table_id, cell_ids }
        };
        execute_story_op(store, ctx.scope, op)
    }

    /// Updates table properties on `table_id` within `story`.
    pub fn set_table_properties(
        store: &mut TreePackageStore,
        story: &PartId,
        table_id: NodeId,
        spec: TrackedTablePropertiesSpec,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::SetTablePropertiesTracked {
                table_id,
                spec,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::SetTableProperties {
                table_id,
                style_id: spec.style_id,
                alignment: spec.alignment,
                width_twips: spec.width_twips,
                borders: spec.borders,
                header_row_count: spec.header_row_count,
            }
        };
        execute_story_op(store, ctx.scope, op)
    }

    /// Updates table row properties across `row_ids` within `story`.
    pub fn set_table_row_properties(
        store: &mut TreePackageStore,
        story: &PartId,
        row_ids: Vec<NodeId>,
        spec: TrackedTableRowPropertiesSpec,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::SetTableRowPropertiesTracked {
                row_ids,
                spec,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::SetTableRowProperties {
                row_ids,
                height_twips: spec.height_twips,
                height_rule: spec.height_rule,
                cant_split: spec.cant_split,
                is_header: spec.is_header,
                row_alignment: spec.row_alignment,
                cell_h_align: spec.cell_h_align,
                cell_v_align: spec.cell_v_align,
            }
        };
        execute_story_op(store, ctx.scope, op)
    }

    /// Updates table cell properties across `cell_ids` within `story`.
    pub fn set_table_cell_properties(
        store: &mut TreePackageStore,
        story: &PartId,
        cell_ids: Vec<NodeId>,
        spec: TrackedTableCellPropertiesSpec,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::SetTableCellPropertiesTracked {
                cell_ids,
                spec,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::SetTableCellProperties {
                cell_ids,
                width: spec.width,
                margins: spec.margins,
                wrap_text: spec.wrap_text,
                v_align: spec.v_align,
                h_align: spec.h_align,
            }
        };
        execute_story_op(store, ctx.scope, op)
    }

    /// Updates table grid column widths on `table_id` within `story`.
    pub fn set_table_column_widths(
        store: &mut TreePackageStore,
        story: &PartId,
        table_id: NodeId,
        widths_twips: Vec<i32>,
        cfg: &TrackedAuthoringConfig,
    ) -> Result<(), ReviewError> {
        let ctx = prepare_authoring_context(store.package(), story, cfg)?;
        let op = if ctx.tracked {
            TreeDocOp::SetTableColumnWidthsTracked {
                table_id,
                widths_twips,
                revision_id: ctx.revision_id,
                author: ctx.author,
                date: ctx.date,
            }
        } else {
            TreeDocOp::SetTableColumnWidths {
                table_id,
                widths_twips,
            }
        };
        execute_story_op(store, ctx.scope, op)
    }
}

fn execute_untracked_move(
    store: &mut TreePackageStore,
    story: &PartId,
    scope: StoryScope,
    spec: TrackedMoveSpec,
) -> Result<(), ReviewError> {
    if spec.source_start >= spec.source_end {
        return Err(ReviewError::InvalidInput(
            "move source range must be non-empty".to_owned(),
        ));
    }
    if spec.source_paragraph_id == spec.target_paragraph_id
        && spec.target_offset > spec.source_start
        && spec.target_offset < spec.source_end
    {
        return Err(ReviewError::InvalidInput(
            "move target offset cannot fall inside source range".to_owned(),
        ));
    }
    let part = store
        .package()
        .part(story)
        .ok_or(ReviewError::Rejected(StoreRejection::NodeNotFound))?;
    let src_para = find_element_in_part(part, spec.source_paragraph_id)
        .ok_or(ReviewError::Rejected(StoreRejection::NodeNotFound))?;
    let src_text = project_final_paragraph_text(src_para);
    let moved_units: Vec<u16> = src_text.encode_utf16().collect();
    if spec.source_end > moved_units.len() {
        return Err(ReviewError::Rejected(StoreRejection::InvalidArgs(
            "move source range exceeds paragraph length".to_owned(),
        )));
    }
    let moved_text = String::from_utf16(&moved_units[spec.source_start..spec.source_end])
        .map_err(|_| {
            ReviewError::Rejected(StoreRejection::InvalidArgs(
                "move source range splits UTF-16 surrogate pair".to_owned(),
            ))
        })?;
    let target_offset = if spec.source_paragraph_id == spec.target_paragraph_id
        && spec.target_offset >= spec.source_end
    {
        spec.target_offset - (spec.source_end - spec.source_start)
    } else {
        spec.target_offset
    };
    execute_story_ops(
        store,
        scope,
        [
            TreeDocOp::DeleteText {
                paragraph_id: spec.source_paragraph_id,
                start: spec.source_start,
                end: spec.source_end,
            },
            TreeDocOp::InsertText {
                paragraph_id: spec.target_paragraph_id,
                offset: target_offset,
                text: moved_text,
            },
        ],
    )
}

#[cfg(test)]
mod tests;
