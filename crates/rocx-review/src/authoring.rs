//! Policy-enforced tracked authoring coordinator over [`TreePackageStore`].

use rocx_contracts::{AuthorIdentity, NodeId, PartId};
use rocx_store::{
    DocumentProtectionEdit, NoteKind, OoxmlPackage, OoxmlProperty, REL_TYPE_ENDNOTES,
    REL_TYPE_FOOTER, REL_TYPE_FOOTNOTES, REL_TYPE_HEADER, StoreRejection, StoryScope, TargetMode,
    TransactionOptions, TreeDocOp, TreePackageStore, allocate_next_revision_id, is_valid_xml_text,
    part_name_key, read_document_protection, read_tracking_settings,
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

struct AuthoringContext {
    scope: StoryScope,
    tracked: bool,
    revision_id: i64,
    author: String,
    date: String,
}

pub(crate) fn execute_story_op(
    store: &mut TreePackageStore,
    scope: StoryScope,
    op: TreeDocOp,
) -> Result<(), ReviewError> {
    store
        .transact_story(scope, [op], TransactionOptions::default())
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
        _ => Err(ReviewError::InvalidInput(format!(
            "unsupported story part `{}`",
            story.as_str()
        ))),
    }
}

fn check_authoring_protection(pkg: &OoxmlPackage) -> Result<bool, ReviewError> {
    let prot = read_document_protection(pkg);
    if prot.enforced {
        match prot.edit {
            DocumentProtectionEdit::ReadOnly | DocumentProtectionEdit::Comments => {
                return Err(ReviewError::ProtectedDocument(prot.edit));
            }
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
    let tracked = check_authoring_protection(pkg)?;
    let scope = story_scope_for_part(pkg, story)?;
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
}

#[cfg(test)]
mod tests {
    use rocx_contracts::{AuthorIdentity, PartId, ResourceLimits, RevisionKind};
    use rocx_store::{
        CONTENT_TYPE_DOCUMENT_MAIN, CONTENT_TYPE_HEADER, CONTENT_TYPE_RELS, CONTENT_TYPE_SETTINGS,
        CONTENT_TYPE_STYLES, DocumentProtectionEdit, OPC_CONTENT_TYPES_NS, OPC_RELS_NS,
        OoxmlElement, OoxmlNode, OoxmlPackage, OoxmlProperty, REL_TYPE_HEADER,
        REL_TYPE_OFFICE_DOCUMENT, REL_TYPE_SETTINGS, REL_TYPE_STYLES, StoreRejection,
        TreePackageStore, WML_NS, ops::find_element_in_part, project_final_paragraph_text,
        read_tracking_settings, write_zip_deterministic,
    };

    use super::{TrackedAuthoringConfig, TrackedAuthoringEngine};
    use crate::error::ReviewError;
    use crate::inventory::RevisionInventory;
    use crate::limits::MAX_AUTHOR_NAME_BYTES;

    fn build_pkg(body_xml: &str, settings_xml: &str, header_xml: Option<&str>) -> OoxmlPackage {
        let mut ct = format!(
            r#"<Types xmlns="{OPC_CONTENT_TYPES_NS}"><Default Extension="rels" ContentType="{CONTENT_TYPE_RELS}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{CONTENT_TYPE_DOCUMENT_MAIN}"/><Override PartName="/word/styles.xml" ContentType="{CONTENT_TYPE_STYLES}"/><Override PartName="/word/settings.xml" ContentType="{CONTENT_TYPE_SETTINGS}"/>"#
        );
        let mut doc_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_STYLES}" Target="styles.xml"/><Relationship Id="rId2" Type="{REL_TYPE_SETTINGS}" Target="settings.xml"/>"#
        );
        if header_xml.is_some() {
            ct.push_str(&format!(
                r#"<Override PartName="/word/header1.xml" ContentType="{CONTENT_TYPE_HEADER}"/>"#
            ));
            doc_rels.push_str(&format!(
                r#"<Relationship Id="rId3" Type="{REL_TYPE_HEADER}" Target="header1.xml"/>"#
            ));
        }
        ct.push_str("</Types>");
        doc_rels.push_str("</Relationships>");
        let root_rels = format!(
            r#"<Relationships xmlns="{OPC_RELS_NS}"><Relationship Id="rId1" Type="{REL_TYPE_OFFICE_DOCUMENT}" Target="word/document.xml"/></Relationships>"#
        );
        let doc_xml =
            format!(r#"<w:document xmlns:w="{WML_NS}"><w:body>{body_xml}</w:body></w:document>"#);
        let styles = format!(
            r#"<w:styles xmlns:w="{WML_NS}"><w:style w:type="paragraph" w:default="1" w:styleId="Normal"><w:name w:val="Normal"/></w:style></w:styles>"#
        );
        let settings = format!(r#"<w:settings xmlns:w="{WML_NS}">{settings_xml}</w:settings>"#);
        let mut entries = vec![
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ];
        if let Some(hdr) = header_xml {
            entries.push(("word/header1.xml".to_owned(), hdr.as_bytes()));
        }
        let bytes = write_zip_deterministic(&entries).unwrap();
        OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT)
            .unwrap()
            .0
    }

    fn cfg(name: &str) -> TrackedAuthoringConfig {
        TrackedAuthoringConfig {
            author: AuthorIdentity::new(name, None).unwrap(),
            date_override: Some("2026-11-22T09:55:00Z".to_owned()),
        }
    }

    fn subtree_has_local(elem: &OoxmlElement, local: &str) -> bool {
        if elem.is_wml(local) {
            return true;
        }
        elem.children.iter().any(|c| match c {
            OoxmlNode::Element(ce) => subtree_has_local(ce, local),
            OoxmlNode::Text(_) => false,
        })
    }

    fn has_nested_del_inside_ins(elem: &OoxmlElement) -> bool {
        fn walk(node: &OoxmlElement, in_ins: bool) -> bool {
            let now_in_ins = in_ins || node.is_wml("ins");
            if in_ins && (node.is_wml("del") || node.is_wml("delText")) {
                return true;
            }
            node.children.iter().any(|c| match c {
                OoxmlNode::Element(ce) => walk(ce, now_in_ins),
                OoxmlNode::Text(_) => false,
            })
        }
        walk(elem, false)
    }

    fn verify_protection_and_locked_sdt(body_id: &PartId, alice: &TrackedAuthoringConfig) {
        let mut ro_store = TreePackageStore::new(build_pkg(
            "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
            r#"<w:documentProtection w:edit="readOnly" w:enforcement="1"/>"#,
            None,
        ));
        let ro_p = ro_store.body().index().paragraphs()[0];
        let err_ro =
            TrackedAuthoringEngine::insert_text(&mut ro_store, body_id, ro_p, 0, "X", alice)
                .unwrap_err();
        assert_eq!(
            err_ro,
            ReviewError::ProtectedDocument(DocumentProtectionEdit::ReadOnly)
        );
        assert_eq!(err_ro.disabled_reason_key(), Some("disabledReason.viewing"));
        assert_eq!(
            TrackedAuthoringEngine::set_track_revisions(&mut ro_store, true).unwrap_err(),
            ReviewError::ProtectedDocument(DocumentProtectionEdit::ReadOnly)
        );

        let mut c_store = TreePackageStore::new(build_pkg(
            "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
            r#"<w:documentProtection w:edit="comments" w:enforcement="1"/>"#,
            None,
        ));
        let c_p = c_store.body().index().paragraphs()[0];
        let err_c = TrackedAuthoringEngine::insert_text(&mut c_store, body_id, c_p, 0, "X", alice)
            .unwrap_err();
        assert_eq!(
            err_c,
            ReviewError::ProtectedDocument(DocumentProtectionEdit::Comments)
        );
        assert_eq!(err_c.disabled_reason_key(), Some("disabledReason.viewing"));
        assert_eq!(
            TrackedAuthoringEngine::set_run_properties(
                &mut c_store,
                body_id,
                c_p,
                0,
                5,
                vec![OoxmlProperty::flag("b")],
                alice,
            )
            .unwrap_err(),
            ReviewError::ProtectedDocument(DocumentProtectionEdit::Comments)
        );

        let mut tc_store = TreePackageStore::new(build_pkg(
            "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
            r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
            None,
        ));
        let tc_p = tc_store.body().index().paragraphs()[0];
        let err_tc = TrackedAuthoringEngine::set_track_revisions(&mut tc_store, false).unwrap_err();
        assert_eq!(
            err_tc,
            ReviewError::ProtectedDocument(DocumentProtectionEdit::TrackedChanges)
        );
        assert_eq!(
            err_tc.disabled_reason_key(),
            Some("disabledReason.trackedOnly")
        );
        TrackedAuthoringEngine::insert_text(&mut tc_store, body_id, tc_p, 5, "!", alice).unwrap();
        let tc_inv = RevisionInventory::scan(tc_store.package()).unwrap();
        assert_eq!(tc_inv.groups.len(), 1);
        assert_eq!(tc_inv.groups[0].primary_kind, RevisionKind::Insertion);

        let mut locked_store = TreePackageStore::new(build_pkg(
            r#"<w:sdt><w:sdtPr><w:lock w:val="contentLocked"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Lock</w:t></w:r></w:p></w:sdtContent></w:sdt>"#,
            "",
            None,
        ));
        let lock_p = locked_store.body().index().paragraphs()[0];
        let err_lock =
            TrackedAuthoringEngine::insert_text(&mut locked_store, body_id, lock_p, 0, "X", alice)
                .unwrap_err();
        assert_eq!(
            err_lock,
            ReviewError::Rejected(StoreRejection::ContentControlLocked)
        );
        assert_eq!(
            err_lock.disabled_reason_key(),
            Some("disabledReason.contentLocked")
        );

        let mut oversized_cfg = cfg("Alice");
        oversized_cfg.author.name = "A".repeat(MAX_AUTHOR_NAME_BYTES + 1);
        assert!(matches!(
            TrackedAuthoringEngine::insert_text(
                &mut tc_store,
                body_id,
                tc_p,
                0,
                "X",
                &oversized_cfg,
            ),
            Err(ReviewError::ResourceLimitExceeded(_))
        ));
    }

    fn verify_do_not_track_formatting(body_id: &PartId, alice: &TrackedAuthoringConfig) {
        let mut dntf_store = TreePackageStore::new(build_pkg(
            r#"<w:p><w:r><w:t>Plain</w:t></w:r><w:ins w:id="1" w:author="Alice"><w:r><w:t>Ins</w:t></w:r></w:ins></w:p>"#,
            r#"<w:trackRevisions/><w:doNotTrackFormatting/><w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
            None,
        ));
        let p_id = dntf_store.body().index().paragraphs()[0];

        TrackedAuthoringEngine::set_run_properties(
            &mut dntf_store,
            body_id,
            p_id,
            0,
            8,
            vec![OoxmlProperty::flag("b")],
            alice,
        )
        .unwrap();
        TrackedAuthoringEngine::set_paragraph_properties(
            &mut dntf_store,
            body_id,
            p_id,
            vec![OoxmlProperty::val("jc", "center")],
            alice,
        )
        .unwrap();

        let para = find_element_in_part(dntf_store.package().main_part(), p_id).unwrap();
        assert!(!subtree_has_local(para, "rPrChange"));
        assert!(!subtree_has_local(para, "pPrChange"));
        assert!(subtree_has_local(para, "ins"));
        assert!(subtree_has_local(para, "b"));
        assert!(subtree_has_local(para, "jc"));

        let inv = RevisionInventory::scan(dntf_store.package()).unwrap();
        assert_eq!(inv.groups.len(), 1);
        assert_eq!(inv.groups[0].primary_kind, RevisionKind::Insertion);

        let mut fmt_store = TreePackageStore::new(build_pkg(
            "<w:p><w:r><w:t>TrackedFmt</w:t></w:r></w:p>",
            r#"<w:trackRevisions/>"#,
            None,
        ));
        let fp = fmt_store.body().index().paragraphs()[0];
        TrackedAuthoringEngine::set_run_properties(
            &mut fmt_store,
            body_id,
            fp,
            0,
            10,
            vec![OoxmlProperty::flag("b")],
            alice,
        )
        .unwrap();
        TrackedAuthoringEngine::set_paragraph_properties(
            &mut fmt_store,
            body_id,
            fp,
            vec![OoxmlProperty::val("jc", "right")],
            alice,
        )
        .unwrap();
        let f_para = find_element_in_part(fmt_store.package().main_part(), fp).unwrap();
        assert!(subtree_has_local(f_para, "rPrChange"));
        assert!(subtree_has_local(f_para, "pPrChange"));
    }

    #[test]
    fn tracked_authoring_enforces_protection_do_not_track_formatting_and_same_author_deletion() {
        let body_id = PartId::new("word/document.xml").unwrap();
        let hdr_id = PartId::new("word/header1.xml").unwrap();
        let alice = cfg("Alice");
        let bob = cfg("Bob");

        verify_protection_and_locked_sdt(&body_id, &alice);
        verify_do_not_track_formatting(&body_id, &alice);

        let hdr_xml =
            format!(r#"<w:hdr xmlns:w="{WML_NS}"><w:p><w:r><w:t>Hdr</w:t></w:r></w:p></w:hdr>"#);
        let mut store = TreePackageStore::new(build_pkg(
            "<w:p><w:r><w:t>Base</w:t></w:r></w:p>",
            "",
            Some(&hdr_xml),
        ));
        let p0 = store.body().index().paragraphs()[0];
        let hdr_p = store.package().part(&hdr_id).unwrap().root.children[0]
            .as_element()
            .unwrap()
            .id;

        // Tracking OFF emits direct Phase 1 edits with zero revision nodes.
        TrackedAuthoringEngine::insert_text(&mut store, &body_id, p0, 4, "!", &alice).unwrap();
        assert!(
            RevisionInventory::scan(store.package())
                .unwrap()
                .groups
                .is_empty()
        );
        assert_eq!(
            project_final_paragraph_text(
                find_element_in_part(store.package().main_part(), p0).unwrap()
            ),
            "Base!"
        );

        // Enable tracking and test same-author vs cross-author deletion, header edit, split/join, and single undo.
        TrackedAuthoringEngine::set_track_revisions(&mut store, true).unwrap();
        assert!(read_tracking_settings(store.package()).track_revisions);

        TrackedAuthoringEngine::insert_text(&mut store, &body_id, p0, 5, " hello world", &alice)
            .unwrap();
        TrackedAuthoringEngine::delete_range(&mut store, &body_id, p0, 11, 17, &alice).unwrap();
        let p_same = find_element_in_part(store.package().main_part(), p0).unwrap();
        assert_eq!(project_final_paragraph_text(p_same), "Base! hello");
        assert!(!has_nested_del_inside_ins(p_same));

        TrackedAuthoringEngine::delete_range(&mut store, &body_id, p0, 0, 5, &bob).unwrap();
        let p_cross = find_element_in_part(store.package().main_part(), p0).unwrap();
        assert_eq!(project_final_paragraph_text(p_cross), " hello");
        assert!(subtree_has_local(p_cross, "del"));

        TrackedAuthoringEngine::split_paragraph(&mut store, &body_id, p0, 6, &alice).unwrap();
        let p1 = store.body().index().paragraphs()[1];
        TrackedAuthoringEngine::join_paragraphs(&mut store, &body_id, p0, p1, &alice).unwrap();
        assert!(subtree_has_local(
            find_element_in_part(store.package().main_part(), p0).unwrap(),
            "del"
        ));

        TrackedAuthoringEngine::insert_text(&mut store, &hdr_id, hdr_p, 3, "Edit", &alice).unwrap();
        let hdr_p_after =
            find_element_in_part(store.package().part(&hdr_id).unwrap(), hdr_p).unwrap();
        assert_eq!(project_final_paragraph_text(hdr_p_after), "HdrEdit");
        assert!(subtree_has_local(hdr_p_after, "ins"));

        // Single store.undo() reverts the header edit cleanly.
        assert!(store.undo().is_some());
        let hdr_p_undone =
            find_element_in_part(store.package().part(&hdr_id).unwrap(), hdr_p).unwrap();
        assert_eq!(project_final_paragraph_text(hdr_p_undone), "Hdr");
        assert!(!subtree_has_local(hdr_p_undone, "ins"));
    }

    #[test]
    fn tracked_authoring_propagates_suppress_line_numbers_and_ppr_change() {
        let body_id = PartId::new("word/document.xml").unwrap();
        let alice = cfg("Alice");
        let mut store = TreePackageStore::new(build_pkg(
            r#"<w:p><w:pPr><w:jc w:val="center"/></w:pPr><w:r><w:t>Tracked</w:t></w:r></w:p>"#,
            r#"<w:trackRevisions/>"#,
            None,
        ));
        let p0 = store.body().index().paragraphs()[0];

        TrackedAuthoringEngine::set_paragraph_properties_with_line_numbers(
            &mut store,
            &body_id,
            p0,
            vec![OoxmlProperty::val("jc", "center")],
            Some(true),
            &alice,
        )
        .unwrap();

        let para = find_element_in_part(store.package().main_part(), p0).unwrap();
        assert!(subtree_has_local(para, "pPrChange"));
        assert!(subtree_has_local(para, "suppressLineNumbers"));
        assert!(subtree_has_local(para, "jc"));

        let inv = RevisionInventory::scan(store.package()).unwrap();
        assert_eq!(inv.groups.len(), 1);
        assert_eq!(inv.groups[0].primary_kind, RevisionKind::FormatChange);

        // Clearing suppress_line_numbers preserves D8 props and updates pPrChange cleanly.
        TrackedAuthoringEngine::set_paragraph_properties_with_line_numbers(
            &mut store,
            &body_id,
            p0,
            vec![OoxmlProperty::val("jc", "center")],
            Some(false),
            &alice,
        )
        .unwrap();
        let para_cleared = find_element_in_part(store.package().main_part(), p0).unwrap();
        let ppr_cleared = para_cleared
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pPr"))
            .unwrap();
        let live_has_sup = ppr_cleared
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .any(|e| e.is_wml("suppressLineNumbers"));
        assert!(
            !live_has_sup,
            "live pPr must not retain suppressLineNumbers"
        );
        let ppr_change = ppr_cleared
            .children
            .iter()
            .filter_map(OoxmlNode::as_element)
            .find(|e| e.is_wml("pPrChange"))
            .expect("pPrChange must exist");
        assert!(
            subtree_has_local(ppr_change, "suppressLineNumbers"),
            "pPrChange snapshot must retain prior suppressLineNumbers"
        );
        assert!(subtree_has_local(ppr_cleared, "jc"));
    }
}
