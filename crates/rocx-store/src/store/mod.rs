//! Atomic document/package stores, O(1) undo/redo, rollback, and semantic model changes.

pub mod document_store;
pub mod history;
pub mod package_store;

use rocx_contracts::{NodeId, PartId, RevisionId};
use serde::{Deserialize, Serialize};

pub use document_store::{
    TransactionContext, TreeDocumentStore, is_drawing_editable, is_paragraph_forms_protected,
};
pub use history::{DEFAULT_HISTORY_LIMIT, HistoryEntry, HistoryGroup, SelectionMark};
pub use package_store::{
    DEFAULT_MAX_EDITABLE_STORY_PARTS, TreePackageStore, scrub_privacy_metadata,
};

pub use crate::ops::{
    ACCEPTED_PARAGRAPH_PROPERTIES, ACCEPTED_RUN_PROPERTIES, ADDITIVE_RUN_PROPERTIES,
    BorderEdgeName, BorderEdgeWrite, CaptionPosition, CompiledIndexParagraph,
    CompressedImageTarget, ContentControlKind, ContentControlListItem, ContentControlLock,
    ContentControlValue, DrawingAnchorSpec, DrawingCrop, DrawingPositionSpec, DrawingWrap,
    DrawingWrapText, EquationInput, HeaderFooterKind, HeaderFooterSlotSummary, HeaderFooterType,
    HorizontalAlign, HorizontalPlacement, HorizontalRelativeFrom, ImpactClass, IndexEntrySpec,
    LegacyFormFieldKind, LegacyFormFieldSpec, LifecycleOp, ListKind, MAX_LINKED_TEXTBOX_CHAIN,
    MAX_SECTION_COLUMNS, MultilevelListLevelSpec,
    MultilevelListSpec, NoteNumberFormat, NotePosition, NoteRestartRule,
    NumberingDefinitionSummary, OoxmlProperty, PageBordersDisplay, PageBordersOffset,
    PageBordersSpec, PageBordersZOrder, PageFieldKind, PageOrientation, SectionBreakType,
    SectionColumnEntry, SectionColumnsSpec, SectionHeaderFooterSummary, SectionPageSetupSpec,
    SectionVerticalAlign, ShapeInsertSpec, ShapeSummary, ShapeTextInsets, ShapeUpdateSpec,
    ShapeVerticalAnchor, TabAlignment, TabLeader, TabStopWrite, TableAlignment, TableBorderEdge,
    TableBorderWrite, TableCellHorizontalAlignment, TableCellMarginsSpec,
    TableCellVerticalAlignment, TableFloatingPositionSpec, TableLookSpec, TableRowHeightRule,
    TableSortKey, TableSortSpec, TableWidthUnit, ThemeColorSchemeSpec, ThemeFontSchemeSpec,
    TocEntry, TrackedTableCellPropertiesSpec, TrackedTablePropertiesSpec,
    TrackedTableRowPropertiesSpec, TreeDocOp, VerticalAlign, VerticalPlacement,
    VerticalRelativeFrom, WatermarkSpec,
    list_numbering_definitions, read_drawing_effects, read_section_hf_state, read_shape_summary,
    section_anchor_paragraph,
};

/// Note stream kind addressed by [`StoryScope::NotesPart`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum NoteKind {
    /// `word/footnotes.xml`.
    Footnote,
    /// `word/endnotes.xml`.
    Endnote,
}

/// Editable story stream targeted inside [`TreePackageStore`].
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum StoryScope {
    /// Main document story (`word/document.xml`).
    Body,
    /// Header or footer part referenced by relationship ID `rel_id` on main document `.rels`.
    HeaderFooter {
        /// Relationship ID (`rIdN`) from `word/_rels/document.xml.rels`.
        rel_id: String,
    },
    /// Shared footnotes or endnotes part.
    NotesPart {
        /// Footnote vs endnote stream.
        note_kind: NoteKind,
    },
    /// Shared comments part (`word/comments.xml`).
    Comments,
}

/// Provenance tag attached to a committed transaction.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum TransactionOrigin {
    /// Direct local user or API mutation.
    #[default]
    Local,
    /// Reconciliation committed from an editor surface projection.
    Projection,
    /// Snapshot restoration triggered by `undo`.
    Undo,
    /// Snapshot restoration triggered by `redo`.
    Redo,
    /// Remote or synchronized collaboration edit.
    Collaboration,
    /// Internal engine maintenance step.
    System,
    /// Caller-defined custom origin tag.
    Custom(String),
}

/// Options controlling history recording, grouping, origin, and selection restoration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransactionOptions {
    /// Provenance recorded in [`ModelChange`].
    pub origin: TransactionOrigin,
    /// Whether the transaction records an undo entry (`true` by default).
    pub records_history: bool,
    /// Intent token collapsing consecutive same-token edits into one undo entry.
    pub history_group: Option<HistoryGroup>,
    /// Optional minimum [`ImpactClass`] published in [`ModelChange`].
    pub minimum_impact: Option<ImpactClass>,
    /// Selection before the edit, restored by `undo`.
    pub selection_before: Option<SelectionMark>,
    /// Selection after the edit, restored by `redo` and emitted on commit.
    pub selection_after: Option<SelectionMark>,
}

impl Default for TransactionOptions {
    fn default() -> Self {
        Self::interactive()
    }
}

impl TransactionOptions {
    /// Default interactive options (`origin = Local`, `records_history = true`).
    #[must_use]
    pub fn interactive() -> Self {
        Self::with_history(true)
    }

    /// Interactive options with explicit history recording (`origin = Local`, `records_history`).
    #[must_use]
    pub const fn with_history(records_history: bool) -> Self {
        Self {
            origin: TransactionOrigin::Local,
            records_history,
            history_group: None,
            minimum_impact: None,
            selection_before: None,
            selection_after: None,
        }
    }
}

/// Summary published by every committed store mutation, undo, or redo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelChange {
    /// Revision identifier before the change.
    pub from_revision: RevisionId,
    /// Monotonic revision identifier after the change.
    pub to_revision: RevisionId,
    /// Provenance tag.
    pub origin: TransactionOrigin,
    /// Widest layout/render impact induced by the change.
    pub impact: ImpactClass,
    /// Existing nodes modified by the transaction.
    pub dirty_nodes: Vec<NodeId>,
    /// Newly minted nodes.
    pub created_nodes: Vec<NodeId>,
    /// Deleted nodes.
    pub deleted_nodes: Vec<NodeId>,
    /// OPC parts modified by the transaction.
    pub touched_parts: Vec<PartId>,
    /// Story scope when emitted by [`TreePackageStore`].
    pub story: Option<StoryScope>,
    /// Associated caret/selection mark.
    pub selection: Option<SelectionMark>,
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{NodeId, PartId, ResourceLimits};

    use super::{
        HeaderFooterKind, HeaderFooterType, HistoryGroup, ImpactClass, LifecycleOp, ListKind,
        NoteKind, NoteNumberFormat, NotePosition, NoteRestartRule, OoxmlProperty, PageOrientation,
        SectionBreakType, StoryScope, TableAlignment, TableBorderEdge, TableBorderWrite,
        TableCellVerticalAlignment, TableRowHeightRule, TransactionOptions, TreeDocOp,
        TreeDocumentStore, TreePackageStore, WatermarkSpec,
    };
    use crate::errors::StoreRejection;
    use crate::namespaces::{OPC_CONTENT_TYPES_NS, OPC_RELS_NS, WML_NS};
    use crate::opc::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_NUMBERING, CONTENT_TYPE_RELS,
        CONTENT_TYPE_SETTINGS, CONTENT_TYPE_STYLES, REL_TYPE_HEADER, REL_TYPE_NUMBERING,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, write_zip_deterministic,
    };
    use crate::opc::{
        CONTENT_TYPE_ENDNOTES, CONTENT_TYPE_FOOTER, CONTENT_TYPE_FOOTNOTES, REL_TYPE_ENDNOTES,
        REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HYPERLINK, TargetMode,
    };
    use crate::oracle::{canonical_ooxml_fingerprint, diff_semantic_digests, semantic_digest};
    use crate::package::OoxmlPackage;
    use crate::revision_view::project_final_paragraph_text;
    use crate::revision_view::{DocumentProtectionEdit, read_document_protection};
    use crate::tree::OoxmlNode;

    fn build_fixture_package(doc_xml: &str, settings_xml: Option<&str>) -> OoxmlPackage {
        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/></Relationships>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style><w:style w:type="character" w:styleId="HighlightStyle"><w:name w:val="HighlightStyle"/></w:style></w:styles>"#
        );
        let default_settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let settings = settings_xml.unwrap_or(&default_settings);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .expect("zip fixture");
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .expect("open fixture")
            .0
    }

    // Review Focus #3:
    #[test]
    fn phase1_refuses_edits_on_tracked_docs_and_revision_spans_while_preserving_xml() {
        let clean_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Hello</w:t></w:r></w:p></w:body></w:document>"#
        );
        let tracked_settings =
            format!(r#"<w:settings xmlns:w="{WML_NS}"><w:trackRevisions/></w:settings>"#);
        let tracked_pkg = build_fixture_package(&clean_doc, Some(&tracked_settings));
        let original_bytes = tracked_pkg.to_bytes().expect("original tracked bytes");
        let original_fp = canonical_ooxml_fingerprint(tracked_pkg.main_part());
        let original_digest = semantic_digest(&tracked_pkg);

        let mut store = TreeDocumentStore::new(tracked_pkg);
        let p_id = store.index().paragraphs()[0];
        let rev0 = store.revision();

        let err = store
            .transact([TreeDocOp::InsertText {
                paragraph_id: p_id,
                offset: 5,
                text: " world".to_owned(),
            }])
            .expect_err("must refuse edit when <w:trackRevisions/> active");
        assert_eq!(err, StoreRejection::TrackedChangesUnsupported);
        assert_eq!(store.revision(), rev0);
        assert!(!store.can_undo());

        let saved_after_refusal = store.package().to_bytes().expect("save tracked");
        let (reopened_tracked, _) =
            OoxmlPackage::from_bytes(&saved_after_refusal, &ResourceLimits::DEFAULT)
                .expect("reopen tracked");
        assert_eq!(
            canonical_ooxml_fingerprint(reopened_tracked.main_part()),
            original_fp
        );
        assert!(
            diff_semantic_digests(&original_digest, &semantic_digest(&reopened_tracked)).is_empty()
        );
        assert_eq!(saved_after_refusal, original_bytes);

        // Package without <w:trackRevisions/> containing <w:ins> inside p0 and clean p1.
        let mixed_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:t xml:space="preserve">Start </w:t></w:r><w:ins w:id="1" w:author="Alice"><w:r><w:t>abc</w:t></w:r></w:ins><w:r><w:t xml:space="preserve"> End</w:t></w:r></w:p>
                <w:p><w:r><w:t>Clean</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let mixed_pkg = build_fixture_package(&mixed_doc, None);
        let mixed_fp = canonical_ooxml_fingerprint(mixed_pkg.main_part());
        let mut mixed_store = TreeDocumentStore::new(mixed_pkg);
        let ins_p = mixed_store.index().paragraphs()[0];
        let clean_p = mixed_store.index().paragraphs()[1];

        // Overlaps <w:ins> span [6..9]
        let overlap_err = mixed_store
            .transact([TreeDocOp::InsertText {
                paragraph_id: ins_p,
                offset: 7,
                text: "X".to_owned(),
            }])
            .expect_err("must refuse edit overlapping <w:ins>");
        assert_eq!(overlap_err, StoreRejection::TrackedChangesUnsupported);

        let split_overlap_err = mixed_store
            .transact([TreeDocOp::SplitParagraph {
                paragraph_id: ins_p,
                offset: 7,
                tail_style_id: None,
            }])
            .expect_err("must refuse split inside <w:ins>");
        assert_eq!(split_overlap_err, StoreRejection::TrackedChangesUnsupported);

        let del_overlap_err = mixed_store
            .transact([TreeDocOp::DeleteText {
                paragraph_id: ins_p,
                start: 5,
                end: 10,
            }])
            .expect_err("must refuse delete overlapping <w:ins>");
        assert_eq!(del_overlap_err, StoreRejection::TrackedChangesUnsupported);

        // Clean edits outside <w:ins> (offset 12 after and offset 0 before) and in clean_p succeed,
        // while <w:ins> XML remains preserved across D9 save/reopen.
        mixed_store
            .transact([TreeDocOp::InsertText {
                paragraph_id: ins_p,
                offset: 12,
                text: "!".to_owned(),
            }])
            .expect("clean edit after <w:ins> at offset 12 succeeds");
        mixed_store
            .transact([TreeDocOp::InsertText {
                paragraph_id: ins_p,
                offset: 0,
                text: "Pre ".to_owned(),
            }])
            .expect("clean edit before <w:ins> at offset 0 succeeds");

        let change = mixed_store
            .transact([TreeDocOp::InsertText {
                paragraph_id: clean_p,
                offset: 5,
                text: " OK".to_owned(),
            }])
            .expect("clean paragraph edit succeeds");
        assert_eq!(change.impact, ImpactClass::TextLocal);
        assert_ne!(
            canonical_ooxml_fingerprint(mixed_store.package().main_part()),
            mixed_fp
        );

        let saved_mixed = mixed_store.package().to_bytes().expect("save mixed");
        let (reopened_mixed, _) =
            OoxmlPackage::from_bytes(&saved_mixed, &ResourceLimits::DEFAULT).expect("reopen mixed");
        let body = &reopened_mixed.main_part().root.children[0]
            .as_element()
            .expect("body");
        let p0_elem = body.children[0].as_element().expect("p0");
        assert_eq!(project_final_paragraph_text(p0_elem), "Pre Start abc En!d");
        let preserved_ins = p0_elem
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("ins"))
            .expect("<w:ins> element must remain preserved in XML");
        assert_eq!(preserved_ins.wml_attr("id"), Some("1"));
        assert_eq!(preserved_ins.wml_attr("author"), Some("Alice"));
        let p1_elem = body.children[1].as_element().expect("p1");
        assert_eq!(project_final_paragraph_text(p1_elem), "Clean OK");
        assert_eq!(
            canonical_ooxml_fingerprint(mixed_store.package().main_part()),
            canonical_ooxml_fingerprint(reopened_mixed.main_part())
        );
        assert!(
            diff_semantic_digests(
                &semantic_digest(mixed_store.package()),
                &semantic_digest(&reopened_mixed)
            )
            .is_empty()
        );
    }

    // Review Focus #4:
    #[test]
    fn rejects_cross_cell_join_and_surrogate_pair_split_atomically() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr>
                        <w:tc><w:p><w:r><w:t>Cell1</w:t></w:r></w:p></w:tc>
                        <w:tc><w:p><w:r><w:t>Cell2</w:t></w:r></w:p></w:tc>
                    </w:tr>
                </w:tbl>
                <w:p><w:r><w:t>a😀b</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let pkg = build_fixture_package(&doc, None);
        let mut store = TreeDocumentStore::new(pkg);
        let cell1_p = store.index().paragraphs()[0];
        let cell2_p = store.index().paragraphs()[1];
        let emoji_p = store.index().paragraphs()[2];
        let rev0 = store.revision();

        // 1) Cross-cell JoinParagraphs fails cleanly with NotAdjacentSiblings.
        let join_err = store
            .transact([TreeDocOp::JoinParagraphs {
                first_id: cell1_p,
                second_id: cell2_p,
            }])
            .expect_err("cross-cell join must be refused");
        assert_eq!(join_err, StoreRejection::NotAdjacentSiblings);
        assert_eq!(store.revision(), rev0);
        assert!(!store.can_undo());

        // 2) UTF-16 offset 2 splits the emoji surrogate pair in "a😀b" (a=0..1, 😀=1..3, b=3..4).
        let ins_err = store
            .transact([TreeDocOp::InsertText {
                paragraph_id: emoji_p,
                offset: 2,
                text: "X".to_owned(),
            }])
            .expect_err("InsertText splitting surrogate pair must fail");
        assert_eq!(ins_err, StoreRejection::SplitsSurrogatePair);

        let del_err = store
            .transact([TreeDocOp::DeleteText {
                paragraph_id: emoji_p,
                start: 0,
                end: 2,
            }])
            .expect_err("DeleteText splitting surrogate pair must fail");
        assert_eq!(del_err, StoreRejection::SplitsSurrogatePair);

        let split_err = store
            .transact([TreeDocOp::SplitParagraph {
                paragraph_id: emoji_p,
                offset: 2,
                tail_style_id: None,
            }])
            .expect_err("SplitParagraph splitting surrogate pair must fail");
        assert_eq!(split_err, StoreRejection::SplitsSurrogatePair);

        assert_eq!(store.revision(), rev0);
        assert!(!store.can_undo());
    }

    #[test]
    fn core_text_formatting_list_section_ops_and_undo_redo_grouping() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:r><w:rPr><w:rStyle w:val="HighlightStyle"/></w:rPr><w:t>Hello</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = build_fixture_package(&doc, None);
        let mut store = TreeDocumentStore::new(pkg);
        let p0 = store.index().paragraphs()[0];

        // 1) InsertText -> SplitParagraph -> SetRunProperties (bold preserving w:rStyle)
        //    -> SetParagraphProperties (jc=center) -> SetListNumbering -> SetSectionProperties
        //    -> JoinParagraphs -> DeleteBlock
        store
            .transact([TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 5,
                text: " world".to_owned(),
            }])
            .expect("insert text");

        store
            .transact([TreeDocOp::SplitParagraph {
                paragraph_id: p0,
                offset: 5,
                tail_style_id: None,
            }])
            .expect("split paragraph");
        assert_eq!(store.index().paragraphs().len(), 2);
        let p1 = store.index().paragraphs()[1];

        store
            .transact([TreeDocOp::SetRunProperties {
                paragraph_id: p0,
                start: 0,
                end: 5,
                properties: vec![OoxmlProperty::flag("b")],
            }])
            .expect("set bold while preserving rStyle");

        // Verify w:rStyle survived on p0's run
        let p0_node = crate::ops::find_element_in_part(store.package().main_part(), p0).unwrap();
        let first_run = p0_node
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("r"))
            .expect("run");
        let rpr = first_run
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .expect("rPr");
        assert!(
            rpr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("rStyle") && e.wml_attr("val") == Some("HighlightStyle")),
            "w:rStyle must survive SetRunProperties"
        );
        assert!(
            rpr.children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("b")),
            "w:b must be written"
        );

        store
            .transact([TreeDocOp::SetParagraphProperties {
                paragraph_id: p0,
                properties: vec![OoxmlProperty::val("jc", "center")],
                suppress_line_numbers: None,
                suppress_auto_hyphens: None,
            }])
            .expect("set jc=center");

        store
            .transact([TreeDocOp::SetListNumbering {
                paragraph_id: p0,
                num_id: Some("1".to_owned()),
                level: Some(0),
                list_kind: Some(ListKind::Bullet),
            }])
            .expect("set list numbering");
        let num_part_id = PartId::new("word/numbering.xml").unwrap();
        assert!(store.package().part(&num_part_id).is_some());
        assert!(
            store
                .package()
                .relationships()
                .find_by_type(Some(store.package().main_part_id()), REL_TYPE_NUMBERING)
                .is_some()
        );
        assert_eq!(
            store
                .package()
                .content_types()
                .resolve("word/numbering.xml"),
            Some(CONTENT_TYPE_NUMBERING)
        );

        store
            .transact([TreeDocOp::SetSectionProperties {
                page_width_twips: Some(11906),
                page_height_twips: Some(16838),
                orientation: Some(PageOrientation::Landscape),
                margin_top_twips: None,
                margin_right_twips: None,
                margin_bottom_twips: None,
                margin_left_twips: None,
                anchor_paragraph_id: None,
            }])
            .expect("set section props");

        store
            .transact([TreeDocOp::JoinParagraphs {
                first_id: p0,
                second_id: p1,
            }])
            .expect("join paragraphs");
        assert_eq!(store.index().paragraphs().len(), 1);

        // Insert a second paragraph then DeleteBlock on it.
        store
            .transact([TreeDocOp::SplitParagraph {
                paragraph_id: p0,
                offset: 5,
                tail_style_id: None,
            }])
            .expect("split again before delete block");
        let tail_id = store.index().paragraphs()[1];
        store
            .transact([TreeDocOp::DeleteBlock { block_id: tail_id }])
            .expect("delete block");
        assert_eq!(store.index().paragraphs().len(), 1);

        // 2) Two transactions sharing same HistoryGroup collapse into 1 undo step.
        let base_snapshot = store.snapshot();
        let group = HistoryGroup::fresh();
        let opts_group = TransactionOptions {
            history_group: Some(group),
            ..TransactionOptions::interactive()
        };
        store
            .transact_with_options(
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "A".to_owned(),
                }],
                opts_group.clone(),
            )
            .expect("group tx 1");
        store
            .transact_with_options(
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 1,
                    text: "B".to_owned(),
                }],
                opts_group,
            )
            .expect("group tx 2");
        assert!(store.undo().is_some());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(base_snapshot.main_part())
        );

        // 3) begin_composition + 3 transactions + end_composition collapse into 1 undo step;
        //    cancel_composition rolls back to pre-composition snapshot.
        let comp_base = store.snapshot();
        store.begin_composition();
        for ch in ["1", "2", "3"] {
            store
                .transact([TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: ch.to_owned(),
                }])
                .expect("comp tx");
        }
        store.end_composition();
        assert!(store.undo().is_some());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(comp_base.main_part())
        );
        assert!(store.redo().is_some());
        assert!(store.undo().is_some());

        store.begin_composition();
        store
            .transact([TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "TMP".to_owned(),
            }])
            .expect("cancelled comp tx");
        store.cancel_composition();
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(comp_base.main_part())
        );

        // 4) catch_unwind guard restores previous Arc snapshot if panic fires mid-transaction.
        let panic_base = store.snapshot();
        let rev_before_panic = store.revision();
        let panic_err = store
            .transact_with(TransactionOptions::interactive(), |ctx| {
                ctx.apply(&TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "PANIC".to_owned(),
                })?;
                panic!("simulated internal panic");
            })
            .expect_err("panic must roll back cleanly");
        assert!(matches!(panic_err, StoreRejection::InvalidOperation(_)));
        assert_eq!(store.revision(), rev_before_panic);
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(panic_base.main_part())
        );

        // Unused imports/coverage smoke check for Tab/Break/Mark/SectionMark/PackageStore types
        let _ = (
            SectionBreakType::Continuous,
            NodeId(1),
            StoryScope::Body,
            CONTENT_TYPE_HEADER,
            REL_TYPE_HEADER,
            TreePackageStore::new(store.snapshot()),
        );
    }

    #[test]
    fn extended_ops_tabs_breaks_borders_marks_list_level_section_mark_and_story_replace() {
        use super::{BorderEdgeName, BorderEdgeWrite, TabAlignment, TabLeader, TabStopWrite};
        use crate::ops::find_element_in_part;

        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:p><w:pPr><w:ind w:left="720" w:right="120"/></w:pPr><w:r><w:rPr><w:rtl/></w:rPr><w:t>Hello world</w:t></w:r></w:p>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:r><w:t>Tail</w:t></w:r></w:p>
                <w:sectPr><w:pgSz w:w="12240" w:h="15840"/><w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440"/></w:sectPr>
            </w:body></w:document>"#
        );
        let pkg = build_fixture_package(&doc, None);
        let mut store = TreeDocumentStore::new(pkg);
        let p0 = store.index().paragraphs()[0];
        let cell_p = store.index().paragraphs()[1];
        let p_tail = store.index().paragraphs()[2];

        // Tab + HardBreak + PageBreak
        store
            .transact([
                TreeDocOp::InsertTab {
                    paragraph_id: p0,
                    offset: 5,
                },
                TreeDocOp::InsertHardBreak {
                    paragraph_id: p0,
                    offset: 6,
                },
                TreeDocOp::InsertPageBreak {
                    paragraph_id: p0,
                    offset: 7,
                },
            ])
            .expect("insert tab and breaks");
        let p0_elem = find_element_in_part(store.package().main_part(), p0).unwrap();
        assert_eq!(
            project_final_paragraph_text(p0_elem),
            "Hello\t\n\u{000C} world"
        );

        // Additive rtl survives omitted SetRunProperties, and non-D8 property rejected.
        let bad_prop = store.transact([TreeDocOp::SetRunProperties {
            paragraph_id: p0,
            start: 0,
            end: 5,
            properties: vec![OoxmlProperty::val("lang", "en-US")],
        }]);
        assert!(matches!(bad_prop, Err(StoreRejection::InvalidArgs(_))));

        store
            .transact([TreeDocOp::SetRunProperties {
                paragraph_id: p0,
                start: 0,
                end: 5,
                properties: vec![OoxmlProperty::flag("b")],
            }])
            .expect("bold preserving additive rtl");
        let p0_after_bold = find_element_in_part(store.package().main_part(), p0).unwrap();
        let r0 = p0_after_bold
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("r"))
            .unwrap();
        let r0_pr = r0
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("rPr"))
            .unwrap();
        assert!(
            r0_pr
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .any(|e| e.is_wml("rtl")),
            "additive w:rtl must survive SetRunProperties"
        );

        // Paragraph mark formatting, tab stops, borders
        store
            .transact([
                TreeDocOp::SetParagraphMarkProperties {
                    paragraph_id: p0,
                    properties: vec![OoxmlProperty::val("sz", "28"), OoxmlProperty::flag("b")],
                },
                TreeDocOp::SetParagraphTabStops {
                    paragraph_id: p0,
                    stops: vec![TabStopWrite {
                        position_twips: 1440,
                        alignment: TabAlignment::Right,
                        leader: TabLeader::Dot,
                    }],
                    in_force_positions_twips: vec![720],
                },
                TreeDocOp::SetParagraphBorders {
                    paragraph_id: p0,
                    edges: vec![
                        BorderEdgeWrite::new(BorderEdgeName::Bottom, "double"),
                        BorderEdgeWrite::new(BorderEdgeName::Top, "single"),
                    ],
                },
            ])
            .expect("mark, tabs, borders");

        // Ordered list numbering + SetListLevel strips level-indent left while preserving right.
        store
            .transact([TreeDocOp::SetListNumbering {
                paragraph_id: p0,
                num_id: Some("1".to_owned()),
                level: Some(0),
                list_kind: Some(ListKind::Ordered),
            }])
            .expect("ordered list");
        store
            .transact([TreeDocOp::SetListLevel {
                paragraph_id: p0,
                level: 2,
            }])
            .expect("list level 2");
        let p0_after_lvl = find_element_in_part(store.package().main_part(), p0).unwrap();
        let ppr = p0_after_lvl
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pPr"))
            .unwrap();
        let ind = ppr
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("ind"))
            .unwrap();
        assert_eq!(ind.wml_attr("left"), None);
        assert_eq!(ind.wml_attr("right"), Some("120"));

        // SetSectionMark rejected inside table cell, succeeds on p0, rejected if repeated.
        assert!(matches!(
            store.transact([TreeDocOp::SetSectionMark {
                paragraph_id: cell_p,
                break_type: Some(SectionBreakType::Continuous),
            }]),
            Err(StoreRejection::InvalidOperation(_))
        ));
        store
            .transact([TreeDocOp::SetSectionMark {
                paragraph_id: p0,
                break_type: Some(SectionBreakType::Continuous),
            }])
            .expect("section mark on p0");
        assert!(matches!(
            store.transact([TreeDocOp::SetSectionMark {
                paragraph_id: p0,
                break_type: None,
            }]),
            Err(StoreRejection::InvalidOperation(_))
        ));

        // D9 save/reopen dual oracles on rich edited state before story replace.
        let bytes = store.package().to_bytes().expect("save");
        let (reopened, _) =
            OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).expect("reopen");
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(reopened.main_part())
        );
        assert!(
            diff_semantic_digests(
                &semantic_digest(store.package()),
                &semantic_digest(&reopened)
            )
            .is_empty()
        );

        // ReplaceStoryBlocks replaces body blocks cleanly while keeping body trailing w:sectPr.
        let body_id = store.package().main_part().root.children[0]
            .as_element()
            .unwrap()
            .id;
        assert!(p_tail != body_id);
        store
            .transact([TreeDocOp::ReplaceStoryBlocks {
                story_root_id: body_id,
                paragraphs: vec!["Alpha".to_owned(), "Beta".to_owned()],
            }])
            .expect("replace story blocks");
        assert_eq!(store.index().paragraphs().len(), 2);
        let body_after = &store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        assert!(
            body_after
                .children
                .last()
                .and_then(OoxmlNode::as_element)
                .is_some_and(|e| e.is_wml("sectPr")),
            "body trailing w:sectPr must survive ReplaceStoryBlocks"
        );
    }

    #[test]
    fn package_store_coordinates_body_header_notes_and_promotes_cross_part_undo() {
        use super::NoteKind;
        use crate::opc::{CONTENT_TYPE_FOOTNOTES, REL_TYPE_FOOTNOTES};

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/><Override PartName="/word/footnotes.xml" ContentType="{CONTENT_TYPE_FOOTNOTES}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/><Relationship Id="rId4" Type="{REL_TYPE_FOOTNOTES}" Target="footnotes.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Body</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rId3" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"/></w:sectPr></w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let header =
            format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Header</w:t></w:r></w:p></w:hdr>"#);
        let footnotes = format!(
            r#"<w:footnotes xmlns:w="{WML_NS}"><w:footnote w:type="separator" w:id="-1"><w:p><w:r><w:separator/></w:r></w:p></w:footnote><w:footnote w:id="1"><w:p><w:r><w:t>Note1</w:t></w:r></w:p></w:footnote></w:footnotes>"#
        );
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/header1.xml".to_owned(), header.as_bytes()),
            ("word/footnotes.xml".to_owned(), footnotes.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

        let mut pkg_store = TreePackageStore::new(pkg);
        let body_p = pkg_store.body().index().paragraphs()[0];
        let hdr_p = pkg_store
            .story_store(StoryScope::HeaderFooter {
                rel_id: "rId3".to_owned(),
            })
            .unwrap()
            .index()
            .paragraphs()[0];
        let fn_p = pkg_store
            .story_store(StoryScope::NotesPart {
                note_kind: NoteKind::Footnote,
            })
            .unwrap()
            .index()
            .paragraphs()[1];

        let c_body = pkg_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 4,
                    text: "!".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert_eq!(c_body.impact, ImpactClass::TextLocal);

        let c_hdr = pkg_store
            .transact_story(
                StoryScope::HeaderFooter {
                    rel_id: "rId3".to_owned(),
                },
                [TreeDocOp::InsertText {
                    paragraph_id: hdr_p,
                    offset: 6,
                    text: " Top".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert_eq!(c_hdr.impact, ImpactClass::Global);

        let c_fn = pkg_store
            .transact_story(
                StoryScope::NotesPart {
                    note_kind: NoteKind::Footnote,
                },
                [TreeDocOp::InsertText {
                    paragraph_id: fn_p,
                    offset: 5,
                    text: " ref".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert_eq!(c_fn.impact, ImpactClass::Global);

        // Cross-part SetListNumbering promotes cleanly to package undo.
        let c_num = pkg_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetListNumbering {
                    paragraph_id: body_p,
                    num_id: Some("1".to_owned()),
                    level: Some(0),
                    list_kind: Some(ListKind::Bullet),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        assert_eq!(c_num.impact, ImpactClass::Global);
        let num_id = PartId::new("word/numbering.xml").unwrap();
        assert!(pkg_store.package().part(&num_id).is_some());

        // D9 check
        let saved = pkg_store.package().to_bytes().unwrap();
        let (reopened, _) = OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).unwrap();
        assert!(
            diff_semantic_digests(
                &semantic_digest(pkg_store.package()),
                &semantic_digest(&reopened)
            )
            .is_empty()
        );

        // Undo SetListNumbering (promoted package entry) removes word/numbering.xml cleanly!
        assert!(pkg_store.undo().is_some());
        assert!(pkg_store.package().part(&num_id).is_none());

        // Undo remaining 3 story edits
        assert!(pkg_store.undo().is_some());
        assert!(pkg_store.undo().is_some());
        assert!(pkg_store.undo().is_some());
        assert!(!pkg_store.can_undo());

        // Redo all 4
        for _ in 0..4 {
            assert!(pkg_store.redo().is_some());
        }
        assert!(pkg_store.package().part(&num_id).is_some());
        assert!(!pkg_store.can_redo());
    }

    #[test]
    fn enforces_protection_content_control_locks_and_delete_block_invariants() {
        // 1) ReadOnly and TrackedChanges documentProtection enforcement.
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid><w:tr><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr></w:tbl>
                <w:p><w:r><w:t>Open</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let ro_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="readOnly" w:enforcement="1"/></w:settings>"#
        );
        let mut ro_store = TreeDocumentStore::new(build_fixture_package(&doc, Some(&ro_settings)));
        let open_p = ro_store.index().paragraphs()[2];
        assert_eq!(
            ro_store.transact([TreeDocOp::InsertText {
                paragraph_id: open_p,
                offset: 0,
                text: "X".to_owned(),
            }]),
            Err(StoreRejection::DocumentProtected)
        );

        let forms_settings = format!(
            r#"<w:settings xmlns:w="{WML_NS}"><w:documentProtection w:edit="forms" w:enforcement="1"/></w:settings>"#
        );
        let mut forms_store =
            TreeDocumentStore::new(build_fixture_package(&doc, Some(&forms_settings)));
        assert_eq!(
            forms_store.transact([TreeDocOp::InsertText {
                paragraph_id: open_p,
                offset: 0,
                text: "X".to_owned(),
            }]),
            Err(StoreRejection::DocumentProtected)
        );

        // 2) ContentControlLocked & DeleteBlock BlockRequired guards.
        let mut store = TreeDocumentStore::new(build_fixture_package(&doc, None));
        let locked_p = store.index().paragraphs()[0];
        let cell_p = store.index().paragraphs()[1];
        let tail_p = store.index().paragraphs()[2];

        assert_eq!(
            store.transact([TreeDocOp::InsertText {
                paragraph_id: locked_p,
                offset: 0,
                text: "Edit".to_owned(),
            }]),
            Err(StoreRejection::ContentControlLocked)
        );
        assert_eq!(
            store.transact([TreeDocOp::DeleteBlock { block_id: cell_p }]),
            Err(StoreRejection::BlockRequired)
        );
        // Deleting tail_p leaves trailing w:tbl at end of body -> refused cleanly.
        assert_eq!(
            store.transact([TreeDocOp::DeleteBlock { block_id: tail_p }]),
            Err(StoreRejection::BlockRequired)
        );

        // 3) Section margins leaving non-positive content width fail atomically,
        //    while Orientation swap flips Letter dimensions cleanly.
        assert!(matches!(
            store.transact([TreeDocOp::SetSectionProperties {
                page_width_twips: Some(2000),
                page_height_twips: None,
                orientation: None,
                margin_top_twips: None,
                margin_right_twips: Some(1500),
                margin_bottom_twips: None,
                margin_left_twips: Some(1000),
                anchor_paragraph_id: None,
            }]),
            Err(StoreRejection::InvalidArgs(_))
        ));

        store
            .transact([TreeDocOp::SetSectionProperties {
                page_width_twips: None,
                page_height_twips: None,
                orientation: Some(PageOrientation::Landscape),
                margin_top_twips: None,
                margin_right_twips: None,
                margin_bottom_twips: None,
                margin_left_twips: None,
                anchor_paragraph_id: None,
            }])
            .expect("orientation flip swaps 12240x15840 to 15840x12240");
        let body = store.package().main_part().root.children[0]
            .as_element()
            .unwrap();
        let sect = body
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("sectPr"))
            .unwrap();
        let pg_sz = sect
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pgSz"))
            .unwrap();
        assert_eq!(pg_sz.wml_attr("w"), Some("15840"));
        assert_eq!(pg_sz.wml_attr("h"), Some("12240"));
        assert_eq!(pg_sz.wml_attr("orient"), Some("landscape"));
    }

    #[test]
    fn atomic_batch_failure_rolls_back_and_package_store_enforces_64_story_cap() {
        use super::DEFAULT_MAX_EDITABLE_STORY_PARTS;
        use crate::opc_names::normalize_part_name;
        use crate::package_edit::{add_relationship, ensure_part};
        use crate::tree::build_ooxml_part;
        use crate::xml::read_xml_bounded;

        // 1) Multi-op batch where second op fails atomically discards the first op.
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Start</w:t></w:r></w:p></w:body></w:document>"#
        );
        let mut store = TreeDocumentStore::new(build_fixture_package(&doc, None));
        let p0 = store.index().paragraphs()[0];
        let rev0 = store.revision();
        let snap0 = store.snapshot();

        let err = store
            .transact([
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 5,
                    text: " mutated".to_owned(),
                },
                TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 999,
                    text: " oops".to_owned(),
                },
            ])
            .expect_err("second op out of bounds must fail entire batch");
        assert_eq!(err, StoreRejection::OutOfBounds);
        assert_eq!(store.revision(), rev0);
        assert!(!store.can_undo());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(snap0.main_part())
        );

        // 2) Opening DEFAULT_MAX_EDITABLE_STORY_PARTS (64 = 1 body + 63 headers) succeeds,
        //    and opening a 64th header (65th total story) is refused.
        let mut pkg = build_fixture_package(&doc, None);
        let main_id = pkg.main_part_id().clone();
        let mut rel_ids = Vec::with_capacity(DEFAULT_MAX_EDITABLE_STORY_PARTS);
        for i in 1..=DEFAULT_MAX_EDITABLE_STORY_PARTS {
            let part_name = format!("word/header{i}.xml");
            let hdr_xml = format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p/></w:hdr>"#);
            let raw = read_xml_bounded(hdr_xml.as_bytes(), &ResourceLimits::DEFAULT).unwrap();
            let mut w = crate::errors::WarningCollector::new(8);
            let part = build_ooxml_part(
                normalize_part_name(&part_name).unwrap(),
                CONTENT_TYPE_HEADER,
                &raw,
                &mut w,
            )
            .unwrap();
            ensure_part(&mut pkg, part).unwrap();
            let rid = add_relationship(
                &mut pkg,
                Some(&main_id),
                REL_TYPE_HEADER,
                &format!("header{i}.xml"),
                crate::opc::TargetMode::Internal,
            )
            .unwrap();
            rel_ids.push(rid);
        }

        let mut pkg_store = TreePackageStore::new(pkg);
        for rid in &rel_ids[..DEFAULT_MAX_EDITABLE_STORY_PARTS - 1] {
            pkg_store
                .story_store(StoryScope::HeaderFooter {
                    rel_id: rid.clone(),
                })
                .expect("story within 64 limit should open");
        }
        assert_eq!(
            pkg_store.open_story_count(),
            DEFAULT_MAX_EDITABLE_STORY_PARTS
        );
        let cap_err = pkg_store
            .story_store(StoryScope::HeaderFooter {
                rel_id: rel_ids[DEFAULT_MAX_EDITABLE_STORY_PARTS - 1].clone(),
            })
            .expect_err("65th story must exceed DEFAULT_MAX_EDITABLE_STORY_PARTS");
        assert!(matches!(cap_err, StoreRejection::InvalidOperation(_)));
    }

    #[test]
    fn package_store_history_group_stays_synced_across_interleave_and_promotion() {
        use crate::ops::find_element_in_part;

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Init</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rId3" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"/></w:sectPr></w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let header =
            format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>H</w:t></w:r></w:p></w:hdr>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/header1.xml".to_owned(), header.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

        let mut pkg_store = TreePackageStore::new(pkg);
        let body_p = pkg_store.body().index().paragraphs()[0];
        let hdr_p = pkg_store
            .story_store(StoryScope::HeaderFooter {
                rel_id: "rId3".to_owned(),
            })
            .unwrap()
            .index()
            .paragraphs()[0];

        // 1) Interleaved Body(G) -> HeaderFooter(None) -> Body(G): must produce 3 separate undo steps!
        let g = HistoryGroup::fresh();
        let opts_g = TransactionOptions {
            history_group: Some(g),
            ..TransactionOptions::interactive()
        };
        pkg_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 4,
                    text: "1".to_owned(),
                }],
                opts_g.clone(),
            )
            .unwrap();
        pkg_store
            .transact_story(
                StoryScope::HeaderFooter {
                    rel_id: "rId3".to_owned(),
                },
                [TreeDocOp::InsertText {
                    paragraph_id: hdr_p,
                    offset: 1,
                    text: "2".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();
        pkg_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 5,
                    text: "3".to_owned(),
                }],
                opts_g.clone(),
            )
            .unwrap();

        // 2) Cross-part promotion while sharing the SAME HistoryGroup G: must NOT erase "3"'s entry!
        pkg_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::SetListNumbering {
                    paragraph_id: body_p,
                    num_id: Some("1".to_owned()),
                    level: Some(0),
                    list_kind: Some(ListKind::Bullet),
                }],
                opts_g,
            )
            .unwrap();

        let num_id = PartId::new("word/numbering.xml").unwrap();
        assert!(pkg_store.package().part(&num_id).is_some());

        // Step-by-step undo matches all 4 discrete history entries cleanly without losing any step.
        assert!(pkg_store.can_undo());
        assert!(pkg_store.undo().is_some()); // undo SetListNumbering
        assert!(pkg_store.package().part(&num_id).is_none());
        let p_after_u1 = find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
        assert_eq!(project_final_paragraph_text(p_after_u1), "Init13");

        assert!(pkg_store.can_undo());
        assert!(pkg_store.undo().is_some()); // undo Body "3"
        let p_after_u2 = find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
        assert_eq!(project_final_paragraph_text(p_after_u2), "Init1");

        assert!(pkg_store.can_undo());
        assert!(pkg_store.undo().is_some()); // undo HeaderFooter "2"

        assert!(pkg_store.can_undo());
        assert!(pkg_store.undo().is_some()); // undo Body "1"
        let p_after_u4 = find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
        assert_eq!(project_final_paragraph_text(p_after_u4), "Init");
        assert!(!pkg_store.can_undo());
    }

    #[test]
    fn delete_block_refuses_table_with_cell_and_tbl_pr_ex_revisions() {
        for rev_tag in [
            r#"<w:cellIns w:id="1" w:author="A"/>"#,
            r#"<w:cellDel w:id="1" w:author="A"/>"#,
            r#"<w:cellMerge w:id="1" w:author="A"/>"#,
        ] {
            let doc = format!(
                r#"<w:document xmlns:w="{WML_NS}"><w:body>
                    <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                        <w:tr><w:tc><w:tcPr>{rev_tag}</w:tcPr><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr>
                    </w:tbl>
                    <w:p><w:r><w:t>After</w:t></w:r></w:p>
                </w:body></w:document>"#
            );
            let mut store = TreeDocumentStore::new(build_fixture_package(&doc, None));
            let tbl_id = store.index().tables()[0];
            assert_eq!(
                store.transact([TreeDocOp::DeleteBlock { block_id: tbl_id }]),
                Err(StoreRejection::TrackedChangesUnsupported),
                "table with {rev_tag} must reject DeleteBlock"
            );
        }

        let tbl_ex_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tblPrEx><w:tblPrExChange w:id="1" w:author="A"/></w:tblPrEx><w:tc><w:p><w:r><w:t>Cell</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p><w:r><w:t>After</w:t></w:r></w:p>
            </w:body></w:document>"#
        );
        let mut ex_store = TreeDocumentStore::new(build_fixture_package(&tbl_ex_doc, None));
        let tbl_id = ex_store.index().tables()[0];
        assert_eq!(
            ex_store.transact([TreeDocOp::DeleteBlock { block_id: tbl_id }]),
            Err(StoreRejection::TrackedChangesUnsupported)
        );
    }

    #[test]
    fn failed_transaction_preserves_history_group_and_undo_order_sync() {
        use crate::ops::find_element_in_part;

        let ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/><Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/></Types>"#
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/><Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/></Relationships>"#
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Init</w:t></w:r></w:p><w:sectPr><w:headerReference w:type="default" r:id="rId3" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"/></w:sectPr></w:body></w:document>"#
        );
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}"/>"#);
        let header =
            format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>H</w:t></w:r></w:p></w:hdr>"#);
        let bytes = write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
            ("word/header1.xml".to_owned(), header.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();

        let mut pkg_store = TreePackageStore::new(pkg);
        let body_p = pkg_store.body().index().paragraphs()[0];
        let hdr_p = pkg_store
            .story_store(StoryScope::HeaderFooter {
                rel_id: "rId3".to_owned(),
            })
            .unwrap()
            .index()
            .paragraphs()[0];

        let g1 = HistoryGroup::fresh();
        let opts_g1 = TransactionOptions {
            history_group: Some(g1),
            ..TransactionOptions::interactive()
        };

        // 1) Open group G1 on Body.
        pkg_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 4,
                    text: "1".to_owned(),
                }],
                opts_g1.clone(),
            )
            .unwrap();

        // 2) Failed HeaderFooter transaction (with history_group: None) must leave Body's open G1 intact.
        let hdr_err = pkg_store.transact_story(
            StoryScope::HeaderFooter {
                rel_id: "rId3".to_owned(),
            },
            [TreeDocOp::InsertText {
                paragraph_id: hdr_p,
                offset: 999,
                text: "bad".to_owned(),
            }],
            TransactionOptions::interactive(),
        );
        assert_eq!(hdr_err, Err(StoreRejection::OutOfBounds));

        // 3) Next Body edit in G1 must coalesce cleanly with "1".
        pkg_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 5,
                    text: "2".to_owned(),
                }],
                opts_g1.clone(),
            )
            .unwrap();

        // 4) Failed Body transaction (history_group: None) must also leave open G1 intact.
        let body_err = pkg_store.transact_story(
            StoryScope::Body,
            [TreeDocOp::InsertText {
                paragraph_id: body_p,
                offset: 999,
                text: "bad".to_owned(),
            }],
            TransactionOptions::interactive(),
        );
        assert_eq!(body_err, Err(StoreRejection::OutOfBounds));

        // 5) Next Body edit in G1 must still coalesce cleanly with "1" and "2".
        pkg_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 6,
                    text: "3".to_owned(),
                }],
                opts_g1.clone(),
            )
            .unwrap();

        // Exactly 1 coalesced undo entry exists in both undo_order and body.history.
        assert!(pkg_store.can_undo());
        assert!(pkg_store.undo().is_some());
        let body_after_undo =
            find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
        assert_eq!(project_final_paragraph_text(body_after_undo), "Init");
        assert!(!pkg_store.can_undo());

        // Redo restores all coalesced text atomically.
        assert!(pkg_store.redo().is_some());
        let body_after_redo =
            find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
        assert_eq!(project_final_paragraph_text(body_after_redo), "Init123");
        assert!(!pkg_store.can_redo());

        // 6) Successful HeaderFooter edit with new group G2 closes Body's open group and keeps G2 open for coalescing.
        let g2 = HistoryGroup::fresh();
        let opts_g2 = TransactionOptions {
            history_group: Some(g2),
            ..TransactionOptions::interactive()
        };
        pkg_store
            .transact_story(
                StoryScope::HeaderFooter {
                    rel_id: "rId3".to_owned(),
                },
                [TreeDocOp::InsertText {
                    paragraph_id: hdr_p,
                    offset: 1,
                    text: "A".to_owned(),
                }],
                opts_g2.clone(),
            )
            .unwrap();
        pkg_store
            .transact_story(
                StoryScope::HeaderFooter {
                    rel_id: "rId3".to_owned(),
                },
                [TreeDocOp::InsertText {
                    paragraph_id: hdr_p,
                    offset: 2,
                    text: "B".to_owned(),
                }],
                opts_g2,
            )
            .unwrap();
        // Follow-up Body(G1) cannot coalesce across the committed HeaderFooter edits.
        pkg_store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: body_p,
                    offset: 7,
                    text: "4".to_owned(),
                }],
                opts_g1,
            )
            .unwrap();

        // Undo sequence: Body "4", then coalesced HeaderFooter "AB", then coalesced Body "123".
        assert!(pkg_store.undo().is_some());
        let p_u1 = find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
        assert_eq!(project_final_paragraph_text(p_u1), "Init123");

        assert!(pkg_store.undo().is_some());
        let hdr_part_id = pkg_store
            .open_story(&StoryScope::HeaderFooter {
                rel_id: "rId3".to_owned(),
            })
            .unwrap()
            .target_part_id()
            .clone();
        let h_u2 =
            find_element_in_part(pkg_store.package().part(&hdr_part_id).unwrap(), hdr_p).unwrap();
        assert_eq!(project_final_paragraph_text(h_u2), "H");

        assert!(pkg_store.undo().is_some());
        let p_u3 = find_element_in_part(pkg_store.package().main_part(), body_p).unwrap();
        assert_eq!(project_final_paragraph_text(p_u3), "Init");
        assert!(!pkg_store.can_undo());
    }

    fn cell_ids_in_table(tbl: &crate::tree::OoxmlElement) -> Vec<Vec<NodeId>> {
        tbl.children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .filter(|e| e.kind == crate::tree::NodeKind::TableRow)
            .map(|tr| {
                tr.children
                    .iter()
                    .filter_map(OoxmlNode::as_element)
                    .filter(|c| c.kind == crate::tree::NodeKind::TableCell)
                    .map(|c| c.id)
                    .collect()
            })
            .collect()
    }

    #[test]
    fn table_ops_edit_grid_merges_and_refuse_invalid_deletes_and_non_rectangles() {
        let pkg = OoxmlPackage::new_blank();
        let mut store = TreeDocumentStore::new(pkg);
        let p0 = store.index().paragraphs()[0];
        store
            .transact([TreeDocOp::InsertText {
                paragraph_id: p0,
                offset: 0,
                text: "Intro".to_owned(),
            }])
            .unwrap();

        // 1) InsertTable (3x3), InsertTableRow, InsertTableColumn, MergeTableCells (2x2 rect),
        //    SplitTableCell, SetTableColumnWidths, SetTableRowHeight, SetTableProperties,
        //    SetTableCellBorders/Fill/VAlign.
        let insert_change = store
            .transact([TreeDocOp::InsertTable {
                anchor_block_id: p0,
                insert_after: true,
                rows: 3,
                cols: 3,
                column_widths_twips: Some(vec![2000, 2000, 2000]),
                style_id: Some("TableGrid".to_owned()),
            }])
            .expect("insert 3x3 table");
        assert_eq!(insert_change.impact, ImpactClass::FlowStructural);
        assert_eq!(store.index().tables().len(), 1);
        let tbl_id = store.index().tables()[0];

        // Put distinct text in cells (0,0) and (0,1) before merging (0,0)..(1,1).
        let tbl_elem = crate::ops::find_element_in_part(store.package().main_part(), tbl_id)
            .unwrap()
            .clone();
        let rows_before = cell_ids_in_table(&tbl_elem);
        assert_eq!(rows_before.len(), 3);
        assert_eq!(rows_before[0].len(), 3);

        let c00_p =
            crate::ops::find_element_in_part(store.package().main_part(), rows_before[0][0])
                .unwrap()
                .children[1]
                .as_element()
                .unwrap()
                .id;
        let c01_p =
            crate::ops::find_element_in_part(store.package().main_part(), rows_before[0][1])
                .unwrap()
                .children[1]
                .as_element()
                .unwrap()
                .id;
        store
            .transact([
                TreeDocOp::InsertText {
                    paragraph_id: c00_p,
                    offset: 0,
                    text: "TopLeft".to_owned(),
                },
                TreeDocOp::InsertText {
                    paragraph_id: c01_p,
                    offset: 0,
                    text: "TopRight".to_owned(),
                },
            ])
            .unwrap();

        // Non-rectangular L-shape merge fails atomically with CellsNotRectangle.
        let rev_before_bad_merge = store.revision();
        let l_shape_err = store
            .transact([TreeDocOp::MergeTableCells {
                table_id: tbl_id,
                cell_ids: vec![rows_before[0][0], rows_before[0][1], rows_before[1][0]],
            }])
            .expect_err("L-shape merge must fail");
        assert_eq!(l_shape_err, StoreRejection::CellsNotRectangle);
        assert_eq!(store.revision(), rev_before_bad_merge);

        // 2x2 rectangular merge succeeds.
        store
            .transact([TreeDocOp::MergeTableCells {
                table_id: tbl_id,
                cell_ids: vec![
                    rows_before[0][0],
                    rows_before[0][1],
                    rows_before[1][0],
                    rows_before[1][1],
                ],
            }])
            .expect("2x2 merge succeeds");

        // Split the 2x2 merged cell back into 2x2.
        store
            .transact([TreeDocOp::SplitTableCell {
                cell_id: rows_before[0][0],
                rows: 2,
                cols: 2,
            }])
            .expect("split merged 2x2 cell");

        // Insert row & column, set column widths, row height, table properties, cell styling.
        store
            .transact([
                TreeDocOp::InsertTableRow {
                    table_id: tbl_id,
                    row_index: 3,
                },
                TreeDocOp::InsertTableColumn {
                    table_id: tbl_id,
                    col_index: 3,
                    width_twips: Some(1800),
                },
                TreeDocOp::SetTableColumnWidths {
                    table_id: tbl_id,
                    widths_twips: vec![1500, 1500, 1500, 1800],
                },
                TreeDocOp::SetTableProperties {
                    table_id: tbl_id,
                    style_id: Some(Some("TableGrid".to_owned())),
                    alignment: Some(Some(TableAlignment::Center)),
                    width_twips: Some(Some(6300)),
                    borders: Some(vec![TableBorderWrite::new(TableBorderEdge::Top, "single")]),
                    header_row_count: Some(1),
                },
            ])
            .expect("table row/col/width/properties");

        let tbl_after_ins = crate::ops::find_element_in_part(store.package().main_part(), tbl_id)
            .unwrap()
            .clone();
        let row0_id = tbl_after_ins
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.kind == crate::tree::NodeKind::TableRow)
            .unwrap()
            .id;
        let first_cell_id = cell_ids_in_table(&tbl_after_ins)[0][0];
        store
            .transact([
                TreeDocOp::SetTableRowHeight {
                    row_id: row0_id,
                    height_twips: Some(480),
                    rule: Some(TableRowHeightRule::AtLeast),
                },
                TreeDocOp::SetTableCellBorders {
                    cell_ids: vec![first_cell_id],
                    borders: vec![TableBorderWrite {
                        color: Some("2F5597".to_owned()),
                        size_eighths_pt: Some(8),
                        ..TableBorderWrite::new(TableBorderEdge::Bottom, "single")
                    }],
                },
                TreeDocOp::SetTableCellFill {
                    cell_ids: vec![first_cell_id],
                    fill_hex: Some("D9E2F3".to_owned()),
                },
                TreeDocOp::SetTableCellVerticalAlignment {
                    cell_ids: vec![first_cell_id],
                    alignment: Some(TableCellVerticalAlignment::Center),
                },
            ])
            .expect("row height and cell styling");

        // 2) DeleteTableRow on a 1-row table and DeleteTableColumn on a 1-col table fail (`BlockRequired`).
        let small_doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body>
                <w:tbl><w:tblGrid><w:gridCol w:w="2400"/></w:tblGrid>
                    <w:tr><w:tc><w:p><w:r><w:t>Only</w:t></w:r></w:p></w:tc></w:tr>
                </w:tbl>
                <w:p/>
            </w:body></w:document>"#
        );
        let small_pkg = build_fixture_package(&small_doc, None);
        let mut small_store = TreeDocumentStore::new(small_pkg);
        let small_tbl = small_store.index().tables()[0];
        let small_row =
            crate::ops::find_element_in_part(small_store.package().main_part(), small_tbl)
                .unwrap()
                .children
                .iter()
                .filter_map(OoxmlNode::as_element)
                .find(|e| e.kind == crate::tree::NodeKind::TableRow)
                .unwrap()
                .id;
        assert_eq!(
            small_store.transact([TreeDocOp::DeleteTableRow { row_id: small_row }]),
            Err(StoreRejection::BlockRequired)
        );
        assert_eq!(
            small_store.transact([TreeDocOp::DeleteTableColumn {
                table_id: small_tbl,
                col_index: 0,
            }]),
            Err(StoreRejection::BlockRequired)
        );

        // 3) Result passes D9 save/reopen dual-oracle check.
        let saved = store.package().to_bytes().expect("save table doc");
        let (reopened, warnings) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen table doc");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(reopened.main_part())
        );
        assert!(
            diff_semantic_digests(
                &semantic_digest(store.package()),
                &semantic_digest(&reopened)
            )
            .is_empty()
        );
    }

    #[test]
    fn hyperlink_ops_sanitize_urls_and_prevent_nesting_and_bookmarks_insert_cleanly() {
        let doc = format!(
            r#"<w:document xmlns:w="{WML_NS}"><w:body><w:p><w:r><w:t>Click here now</w:t></w:r></w:p></w:body></w:document>"#
        );
        let pkg = build_fixture_package(&doc, None);
        let mut store = TreePackageStore::new(pkg);
        let p0 = store.body().index().paragraphs()[0];

        // 1) Disallowed scheme rejected cleanly.
        let bad = store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertHyperlink {
                    paragraph_id: p0,
                    start: 6,
                    end: 10,
                    url: Some("javascript:alert(1)".to_owned()),
                    anchor: None,
                    tooltip: None,
                }],
                TransactionOptions::interactive(),
            )
            .expect_err("javascript: URL must be rejected");
        assert!(matches!(bad, StoreRejection::InvalidArgs(_)));

        // 2) Valid external URL wraps range in <w:hyperlink r:id="..."> and creates .rels entry.
        let change = store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertHyperlink {
                    paragraph_id: p0,
                    start: 6,
                    end: 10,
                    url: Some("https://example.com".to_owned()),
                    anchor: None,
                    tooltip: Some("Example".to_owned()),
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert valid hyperlink");
        assert_eq!(change.impact, ImpactClass::Global);
        let main_id = store.package().main_part_id().clone();
        assert!(
            store
                .package()
                .relationships()
                .for_owner(Some(&main_id))
                .iter()
                .any(|r| r.rel_type == REL_TYPE_HYPERLINK
                    && r.target_mode == TargetMode::External
                    && r.raw_target == "https://example.com")
        );

        // 3) Overlapping/nesting an existing hyperlink is rejected.
        let overlap = store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertHyperlink {
                    paragraph_id: p0,
                    start: 7,
                    end: 12,
                    url: Some("https://nested.example".to_owned()),
                    anchor: None,
                    tooltip: None,
                }],
                TransactionOptions::interactive(),
            )
            .expect_err("overlapping hyperlink must be rejected");
        assert!(matches!(overlap, StoreRejection::InvalidOperation(_)));

        // 4) Undo removes hyperlink and external relationship cleanly; Redo restores both.
        assert!(store.undo().is_some());
        assert!(
            !store
                .package()
                .relationships()
                .for_owner(Some(&main_id))
                .iter()
                .any(|r| r.rel_type == REL_TYPE_HYPERLINK)
        );
        assert!(store.redo().is_some());
        assert!(
            store
                .package()
                .relationships()
                .for_owner(Some(&main_id))
                .iter()
                .any(|r| r.rel_type == REL_TYPE_HYPERLINK)
        );

        // 5) InsertBookmark / DeleteBookmark mints unique w:id and removes cleanly.
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertBookmark {
                    paragraph_id: p0,
                    start: 0,
                    end: 5,
                    name: "IntroMark".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("insert bookmark");
        assert!(store.body().index().bookmark("IntroMark").is_some());

        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::DeleteBookmark {
                    name: "IntroMark".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .expect("delete bookmark");
        assert!(store.body().index().bookmark("IntroMark").is_none());

        let saved = store.snapshot().to_bytes().expect("save");
        let (reopened, warnings) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen");
        assert!(warnings.is_empty());
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(reopened.main_part())
        );
        assert!(
            diff_semantic_digests(
                &semantic_digest(store.package()),
                &semantic_digest(&reopened)
            )
            .is_empty()
        );
    }

    #[test]
    fn lifecycle_ops_manage_headers_footers_watermarks_protection_and_notes() {
        let pkg = OoxmlPackage::new_blank();
        let mut store = TreePackageStore::new(pkg);
        let p0 = store.body().index().paragraphs()[0];
        store
            .transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Body text".to_owned(),
                }],
                TransactionOptions::interactive(),
            )
            .unwrap();

        // 1) CreateHeaderFooter creates part, rel, [Content_Types] override, and w:headerReference;
        //    DeleteHeaderFooter removes reference and garbage-collects orphaned part/rel/override.
        store
            .apply_lifecycle_op(
                &LifecycleOp::CreateHeaderFooter {
                    section_index: 0,
                    kind: HeaderFooterKind::Header,
                    hf_type: HeaderFooterType::Default,
                },
                TransactionOptions::interactive(),
            )
            .expect("create header");
        let hdr_id = PartId::new("word/header1.xml").unwrap();
        assert!(store.package().part(&hdr_id).is_some());
        assert_eq!(
            store.package().content_types().resolve("word/header1.xml"),
            Some(CONTENT_TYPE_HEADER)
        );
        assert!(
            store
                .package()
                .relationships()
                .find_by_type(Some(store.package().main_part_id()), REL_TYPE_HEADER)
                .is_some()
        );

        store
            .apply_lifecycle_op(
                &LifecycleOp::DeleteHeaderFooter {
                    section_index: 0,
                    kind: HeaderFooterKind::Header,
                    hf_type: HeaderFooterType::Default,
                },
                TransactionOptions::interactive(),
            )
            .expect("delete header");
        assert!(store.package().part(&hdr_id).is_none());
        assert!(
            store
                .package()
                .relationships()
                .find_by_type(Some(store.package().main_part_id()), REL_TYPE_HEADER)
                .is_none()
        );

        // Also create footer + toggle furniture options.
        store
            .apply_lifecycle_op(
                &LifecycleOp::CreateHeaderFooter {
                    section_index: 0,
                    kind: HeaderFooterKind::Footer,
                    hf_type: HeaderFooterType::First,
                },
                TransactionOptions::interactive(),
            )
            .expect("create first footer");
        assert_eq!(
            store.package().content_types().resolve("word/footer1.xml"),
            Some(CONTENT_TYPE_FOOTER)
        );
        assert!(
            store
                .package()
                .relationships()
                .find_by_type(Some(store.package().main_part_id()), REL_TYPE_FOOTER)
                .is_some()
        );
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetSectionFurnitureOptions {
                    even_and_odd_headers: Some(true),
                    different_first_page: Some(true),
                    section_index: Some(0),
                },
                TransactionOptions::interactive(),
            )
            .expect("set furniture options");

        // 2) SetWatermark creates diagonal text watermark in header; survives D9 save/reopen.
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetWatermark {
                    spec: WatermarkSpec::Text {
                        text: "CONFIDENTIAL".to_owned(),
                        font_family: None,
                        color_hex: None,
                        diagonal: true,
                        semitransparent: true,
                    },
                    section_index: Some(0),
                },
                TransactionOptions::interactive(),
            )
            .expect("set diagonal watermark");

        // 3) InsertNote creates word/footnotes.xml with separators (-1, 0) + id=1 + reference;
        //    DeleteNote removes both; undo restores both atomically.
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertNote {
                    note_kind: NoteKind::Footnote,
                    paragraph_id: p0,
                    offset: 4,
                    text: "First note".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert footnote");
        let fn_id = PartId::new("word/footnotes.xml").unwrap();
        let fn_part = store.package().part(&fn_id).expect("footnotes.xml created");
        assert_eq!(fn_part.content_type, CONTENT_TYPE_FOOTNOTES);
        assert!(
            store
                .package()
                .relationships()
                .find_by_type(Some(store.package().main_part_id()), REL_TYPE_FOOTNOTES)
                .is_some()
        );
        assert_eq!(fn_part.root.children.len(), 3);

        store
            .apply_lifecycle_op(
                &LifecycleOp::SetNoteProperties {
                    note_kind: NoteKind::Endnote,
                    section_index: None,
                    position: Some(NotePosition::SectEnd),
                    number_format: Some(NoteNumberFormat::LowerRoman),
                    start_at: Some(1),
                    restart: Some(NoteRestartRule::EachSect),
                },
                TransactionOptions::interactive(),
            )
            .expect("set endnote properties");
        store
            .apply_lifecycle_op(
                &LifecycleOp::InsertNote {
                    note_kind: NoteKind::Endnote,
                    paragraph_id: p0,
                    offset: 9,
                    text: "Endnote text".to_owned(),
                },
                TransactionOptions::interactive(),
            )
            .expect("insert endnote");
        let en_id = PartId::new("word/endnotes.xml").unwrap();
        assert_eq!(
            store.package().part(&en_id).unwrap().content_type,
            CONTENT_TYPE_ENDNOTES
        );
        assert!(
            store
                .package()
                .relationships()
                .find_by_type(Some(store.package().main_part_id()), REL_TYPE_ENDNOTES)
                .is_some()
        );

        store
            .apply_lifecycle_op(
                &LifecycleOp::DeleteNote {
                    note_kind: NoteKind::Footnote,
                    note_id: 1,
                },
                TransactionOptions::interactive(),
            )
            .expect("delete footnote");
        assert_eq!(store.package().part(&fn_id).unwrap().root.children.len(), 2);
        assert!(store.undo().is_some());
        assert_eq!(store.package().part(&fn_id).unwrap().root.children.len(), 3);

        // 4) SetDocumentProtection writes <w:documentProtection> in CT_Settings order and blocks subsequent edits.
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::ReadOnly,
                    enforced: true,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .expect("enable readOnly protection");
        let prot = read_document_protection(store.package());
        assert_eq!(prot.edit, DocumentProtectionEdit::ReadOnly);
        assert!(prot.enforced);
        assert_eq!(
            store.transact_story(
                StoryScope::Body,
                [TreeDocOp::InsertText {
                    paragraph_id: p0,
                    offset: 0,
                    text: "Blocked".to_owned(),
                }],
                TransactionOptions::interactive(),
            ),
            Err(StoreRejection::DocumentProtected)
        );
        store
            .apply_lifecycle_op(
                &LifecycleOp::SetDocumentProtection {
                    edit: DocumentProtectionEdit::None,
                    enforced: false,
                    formatting_restrictions: None,
                },
                TransactionOptions::interactive(),
            )
            .expect("clear protection");

        // 5) D9 save/reopen parity across all parts.
        let saved = store.snapshot().to_bytes().expect("save lifecycle doc");
        let (reopened, warnings) =
            OoxmlPackage::from_bytes(&saved, &ResourceLimits::DEFAULT).expect("reopen lifecycle");
        assert!(warnings.is_empty(), "unexpected warnings: {warnings:?}");
        assert_eq!(
            canonical_ooxml_fingerprint(store.package().main_part()),
            canonical_ooxml_fingerprint(reopened.main_part())
        );
        assert!(
            diff_semantic_digests(
                &semantic_digest(store.package()),
                &semantic_digest(&reopened)
            )
            .is_empty()
        );
    }
}
