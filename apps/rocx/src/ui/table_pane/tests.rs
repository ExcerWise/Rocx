use rocx_commands::{CommandRequest, EditorSession, SessionConfig};
use rocx_contracts::CommandId;
use serde_json::json;

use super::{TableSidebarModel, active_table_node_id};

#[test]
fn table_sidebar_model_hydrates_only_when_caret_is_inside_table() {
    let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
    assert!(TableSidebarModel::from_session(&session).is_none());
    assert!(active_table_node_id(&session).is_none());

    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.insert").unwrap(),
            json!({ "rows": 2, "cols": 3 }),
        ))
        .unwrap();
    let model = TableSidebarModel::from_session(&session).expect("caret inside new table");
    assert_eq!(active_table_node_id(&session), Some(model.table_id));
    assert_eq!(model.col_count, 3);
    assert!(model.auto_fit);

    session
        .execute_command(CommandRequest::new(
            CommandId::new("table.advancedProperties").unwrap(),
            json!({
                "tableId": model.table_id.0,
                "autoFit": false,
                "look": { "firstRow": true, "lastRow": true, "firstColumn": true, "noHBand": true },
            }),
        ))
        .unwrap();
    let updated = TableSidebarModel::from_session(&session).expect("updated table");
    assert!(!updated.auto_fit);
    assert!(updated.look.header_row);
    assert!(updated.look.total_row);
    assert!(updated.look.first_column);
    assert!(!updated.look.banded_rows);
}
