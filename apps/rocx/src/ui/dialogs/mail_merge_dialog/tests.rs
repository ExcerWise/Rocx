use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use serde_json::json;

use super::{
    DIALOG_SCROLLBAR_GUTTER_PX, MAIL_MERGE_LABEL_MIN_HEIGHT_PX, MAIL_MERGE_LIST_BOX_HEIGHT_PX,
    MAIL_MERGE_ROW_HEIGHT_PX, MailMergeDialogState,
};

#[test]
fn mail_merge_dialog_geometry_respects_scrollbar_and_label_bounds() {
    const {
        assert!(DIALOG_SCROLLBAR_GUTTER_PX >= 12.0);
        assert!(MAIL_MERGE_LABEL_MIN_HEIGHT_PX >= 20.0);
        assert!(MAIL_MERGE_ROW_HEIGHT_PX > MAIL_MERGE_LABEL_MIN_HEIGHT_PX);
        assert!(MAIL_MERGE_LIST_BOX_HEIGHT_PX >= MAIL_MERGE_ROW_HEIGHT_PX * 4.0);
    }
}

#[test]
fn mail_merge_dialog_state_syncs_from_session() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.loadDataSource").unwrap(),
            json!({
                "table": {
                    "headers": ["FirstName", "City"],
                    "rows": [["Ada", "London"], ["Grace", "New York"]]
                }
            }),
        ))
        .unwrap();
    session
        .execute_command(CommandRequest::new(
            CommandId::new("mailMerge.setPreviewRecord").unwrap(),
            json!({ "recordIndex": 1 }),
        ))
        .unwrap();

    let mut st = MailMergeDialogState::default();
    st.sync_from_session(&mut session);
    assert_eq!(st.row_count, 2);
    assert_eq!(st.columns, vec!["FirstName", "City"]);
    assert_eq!(st.preview_index, Some(1));
    assert_eq!(
        st.active_pairs.as_ref(),
        &[
            ("FirstName".to_owned(), "Grace".to_owned()),
            ("City".to_owned(), "New York".to_owned()),
        ]
    );
    assert_eq!(st.selected_column_name(), Some("FirstName"));
    assert_eq!(st.output_mode_str(), "singleDocx");
}
