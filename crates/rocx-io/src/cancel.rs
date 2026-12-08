//! Cooperative cancellation shared between a caller and long-running codec work.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::IoError;

/// Cheaply cloneable cancellation flag. All clones observe the same state.
///
/// Codecs call [`CancellationToken::check`] at bounded intervals and abort with
/// [`IoError::Cancelled`] once any clone calls [`CancellationToken::cancel`].
#[derive(Debug, Clone, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    /// Creates a token in the not-cancelled state.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Requests cancellation for this token and every clone of it.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// Returns `true` after any clone called [`CancellationToken::cancel`].
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    /// Returns `Err(IoError::Cancelled)` when cancellation was requested, otherwise `Ok(())`.
    ///
    /// # Errors
    ///
    /// Returns [`IoError::Cancelled`] after cancellation was requested.
    pub fn check(&self) -> Result<(), IoError> {
        if self.is_cancelled() {
            return Err(IoError::Cancelled);
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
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
}
