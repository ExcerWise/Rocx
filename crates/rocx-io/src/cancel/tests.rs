use super::CancellationToken;
use crate::IoError;

#[test]
fn cancellation_token_propagates_across_clones_and_checks() {
    let token = CancellationToken::new();
    let clone = token.clone();
    assert!(!token.is_cancelled());
    assert!(!clone.is_cancelled());
    assert!(token.check().is_ok());

    clone.cancel();
    assert!(clone.is_cancelled());
    assert!(token.is_cancelled());
    assert!(matches!(token.check(), Err(IoError::Cancelled)));
    assert!(matches!(clone.check(), Err(IoError::Cancelled)));
}
