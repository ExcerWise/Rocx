use rocx_layout::CaretPosition;
use rocx_store::{
    OoxmlPackage, OoxmlProperty, StoryScope, TransactionOptions, TreeDocOp,
    project_final_paragraph_text,
};

use super::{FindOptions, compute_word_count, find_all, find_next, replace_all, replace_match};
use crate::error::CommandError;
use crate::limits::{MAX_FIND_MATCHES, MAX_FIND_PATTERN_BYTES};
use crate::selection::DocumentSelection;
use crate::session::{EditorSession, SessionConfig};

fn blank_session() -> EditorSession {
    EditorSession::from_package(OoxmlPackage::new_blank(), None, SessionConfig::default())
        .expect("blank session")
}

fn para_ids(session: &EditorSession) -> Vec<rocx_contracts::NodeId> {
    session.store().body().index().paragraphs().to_vec()
}

fn para_text(session: &EditorSession, idx: usize) -> String {
    let part = session.package().main_part();
    let pid = para_ids(session)[idx];
    let elem = rocx_store::ops::find_element_in_part(part, pid).expect("paragraph");
    project_final_paragraph_text(elem)
}

fn assert_endnote_layout_and_note_cursor(session: &mut EditorSession, p1: rocx_contracts::NodeId) {
    use rocx_store::{LifecycleOp, NoteKind};

    use super::word_count_with_options;

    session
        .apply_lifecycle_op(
            &LifecycleOp::InsertNote {
                note_kind: NoteKind::Endnote,
                paragraph_id: p1,
                offset: 5,
                text: "Endnote tail".to_owned(),
            },
            TransactionOptions::interactive(),
        )
        .expect("insert endnote");
    let _ = session.ensure_layout().expect("layout");
    let laid_out = word_count_with_options(session, true);
    assert!(laid_out.pages >= 1);
    assert!(laid_out.lines >= laid_out.paragraphs);
    assert_eq!(laid_out.words, 9);

    let fn_part_id = rocx_contracts::PartId::new("word/footnotes.xml").unwrap();
    let fn_part = session.package().part(&fn_part_id).expect("footnotes part");
    let fn_note = fn_part
        .root
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|el| super::is_countable_note_element(el, "footnote"))
        .expect("countable footnote");
    let fn_para = fn_note
        .children
        .iter()
        .filter_map(rocx_store::OoxmlNode::as_element)
        .find(|el| el.kind == rocx_store::NodeKind::Paragraph)
        .expect("footnote paragraph")
        .id;
    session
        .set_selection(DocumentSelection::collapsed(
            StoryScope::NotesPart {
                note_kind: NoteKind::Footnote,
            },
            CaretPosition {
                part_id: fn_part_id,
                paragraph_id: fn_para,
                utf16_offset: 0,
            },
        ))
        .expect("caret in footnote");
    let in_note = word_count_with_options(session, true);
    assert_eq!(in_note.words_before_cursor, 4);
    assert_eq!(in_note.words_after_cursor, 5);
    assert_eq!(
        in_note.words_before_cursor + in_note.words_after_cursor,
        in_note.words
    );
    assert_eq!(
        in_note.chars_before_cursor + in_note.chars_after_cursor,
        in_note.chars_with_spaces
    );
}

mod replace_stories_comments;
mod replace_surrogates_whole;
mod word_count_reports;
