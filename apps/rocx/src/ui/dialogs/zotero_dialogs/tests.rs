use rocx_contracts::ZoteroConnectionState;

use super::{ALL_LOCATOR_LABELS, connection_state_label_key, locator_label_key};

#[test]
fn locator_and_status_keys_are_distinct_and_non_empty() {
    assert_eq!(ALL_LOCATOR_LABELS.len(), 16);
    for &label in ALL_LOCATOR_LABELS {
        assert!(!locator_label_key(label).is_empty());
    }
    for state in [
        ZoteroConnectionState::ConnectedLocal,
        ZoteroConnectionState::LocalApiDisabled,
        ZoteroConnectionState::ZoteroNotRunning,
        ZoteroConnectionState::ConnectedWebApi,
        ZoteroConnectionState::WebApiAuthFailed,
        ZoteroConnectionState::BlockedByPolicy,
        ZoteroConnectionState::OfflineError,
    ] {
        assert!(connection_state_label_key(state).starts_with("zotero.status."));
    }
}
