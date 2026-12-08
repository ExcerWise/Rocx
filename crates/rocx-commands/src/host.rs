//! Dual-mode [`DocumentHost`] abstraction for synchronous headless and queued main-thread execution.

use std::sync::mpsc::{self, RecvTimeoutError, TryRecvError};
use std::time::Duration;

use rocx_contracts::CommandId;

use crate::commands::{CanExecuteState, CommandOutcome, CommandRequest};
use crate::error::CommandError;
use crate::limits::{DEFAULT_HOST_QUEUE_CAPACITY, MAX_DRAIN_PER_TICK, MAX_HOST_QUEUE_CAPACITY};
use crate::session::{EditorSession, SessionSnapshot};

const DEFAULT_HOST_REPLY_TIMEOUT: Duration = Duration::from_secs(30);

/// Synchronous or queued command execution surface shared by UI, CLI, and control bridge.
pub trait DocumentHost {
    /// Executes `req` against the hosted [`EditorSession`].
    fn execute(&mut self, req: CommandRequest) -> Result<CommandOutcome, CommandError>;

    /// Evaluates availability and toggle state for `command`.
    fn can_execute(&mut self, command: &CommandId) -> Result<CanExecuteState, CommandError>;
}

/// Direct synchronous [`DocumentHost`] owning an [`EditorSession`] for headless CLI/API runs.
pub struct HeadlessDocumentHost {
    session: EditorSession,
}

impl HeadlessDocumentHost {
    /// Wraps `session` for direct synchronous command dispatch.
    #[must_use]
    pub const fn new(session: EditorSession) -> Self {
        Self { session }
    }

    /// Returns an immutable reference to the owned [`EditorSession`].
    #[must_use]
    pub const fn session(&self) -> &EditorSession {
        &self.session
    }

    /// Returns a mutable reference to the owned [`EditorSession`].
    pub fn session_mut(&mut self) -> &mut EditorSession {
        &mut self.session
    }

    /// Unwraps the owned [`EditorSession`].
    #[must_use]
    pub fn into_session(self) -> EditorSession {
        self.session
    }

    /// Captures a read-only [`SessionSnapshot`] from the owned session.
    #[must_use]
    pub fn snapshot(&self) -> SessionSnapshot {
        self.session.snapshot()
    }
}

impl DocumentHost for HeadlessDocumentHost {
    fn execute(&mut self, req: CommandRequest) -> Result<CommandOutcome, CommandError> {
        self.session.execute_command(req)
    }

    fn can_execute(&mut self, command: &CommandId) -> Result<CanExecuteState, CommandError> {
        Ok(self.session.can_execute(command))
    }
}

enum HostOp {
    Execute {
        req: CommandRequest,
        reply: mpsc::SyncSender<Result<CommandOutcome, CommandError>>,
    },
    CanExecute {
        command: CommandId,
        reply: mpsc::SyncSender<Result<CanExecuteState, CommandError>>,
    },
    Snapshot {
        reply: mpsc::SyncSender<Result<SessionSnapshot, CommandError>>,
    },
}

/// Bounded cross-thread client handle posting commands to a [`HostInbox`].
#[derive(Debug, Clone)]
pub struct HostClient {
    tx: mpsc::SyncSender<HostOp>,
    reply_timeout: Duration,
}

impl HostClient {
    /// Sends `req` to the main-thread [`HostInbox`] and blocks on its one-shot reply channel.
    pub fn send_command(&self, req: CommandRequest) -> Result<CommandOutcome, CommandError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.tx
            .send(HostOp::Execute {
                req,
                reply: reply_tx,
            })
            .map_err(|_| CommandError::InternalError("document host inbox closed".to_owned()))?;
        await_host_reply(reply_rx, self.reply_timeout)
    }

    /// Queries [`CanExecuteState`] for `command` via the main-thread [`HostInbox`].
    pub fn can_execute(&self, command: &CommandId) -> Result<CanExecuteState, CommandError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.tx
            .send(HostOp::CanExecute {
                command: command.clone(),
                reply: reply_tx,
            })
            .map_err(|_| CommandError::InternalError("document host inbox closed".to_owned()))?;
        await_host_reply(reply_rx, self.reply_timeout)
    }

    /// Requests a fresh [`SessionSnapshot`] via the main-thread [`HostInbox`].
    pub fn snapshot(&self) -> Result<SessionSnapshot, CommandError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.tx
            .send(HostOp::Snapshot { reply: reply_tx })
            .map_err(|_| CommandError::InternalError("document host inbox closed".to_owned()))?;
        await_host_reply(reply_rx, self.reply_timeout)
    }

    /// Returns a handle clone configured with a bounded reply `timeout`.
    #[must_use]
    pub fn with_reply_timeout(&self, timeout: Duration) -> Self {
        Self {
            tx: self.tx.clone(),
            reply_timeout: timeout.max(Duration::from_millis(1)),
        }
    }
}

impl DocumentHost for HostClient {
    fn execute(&mut self, req: CommandRequest) -> Result<CommandOutcome, CommandError> {
        self.send_command(req)
    }

    fn can_execute(&mut self, command: &CommandId) -> Result<CanExecuteState, CommandError> {
        HostClient::can_execute(self, command)
    }
}

fn await_host_reply<T>(
    rx: mpsc::Receiver<Result<T, CommandError>>,
    timeout: Duration,
) -> Result<T, CommandError> {
    match rx.recv_timeout(timeout) {
        Ok(res) => res,
        Err(RecvTimeoutError::Disconnected) => Err(CommandError::InternalError(
            "document host closed before replying".to_owned(),
        )),
        Err(RecvTimeoutError::Timeout) => Err(CommandError::InternalError(
            "timed out waiting for document host main thread".to_owned(),
        )),
    }
}

/// Main-thread receiver draining queued [`HostClient`] operations into an [`EditorSession`].
#[derive(Debug)]
pub struct HostInbox {
    rx: mpsc::Receiver<HostOp>,
    max_drain_per_tick: usize,
}

impl HostInbox {
    /// Sets the maximum number of queued requests drained per [`Self::drain_on_main_thread`] call.
    #[must_use]
    pub fn with_max_drain_per_tick(mut self, max_drain: usize) -> Self {
        self.max_drain_per_tick = max_drain.clamp(1, MAX_HOST_QUEUE_CAPACITY);
        self
    }

    /// Drains up to `max_drain_per_tick` queued requests via non-blocking `try_recv()`.
    pub fn drain_on_main_thread(&mut self, session: &mut EditorSession) -> usize {
        let mut processed = 0usize;
        while processed < self.max_drain_per_tick {
            match self.rx.try_recv() {
                Ok(op) => {
                    dispatch_host_op(session, op);
                    processed += 1;
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => break,
            }
        }
        processed
    }
}

fn dispatch_host_op(session: &mut EditorSession, op: HostOp) {
    match op {
        HostOp::Execute { req, reply } => {
            let _ = reply.send(session.execute_command(req));
        }
        HostOp::CanExecute { command, reply } => {
            let _ = reply.send(Ok(session.can_execute(&command)));
        }
        HostOp::Snapshot { reply } => {
            let _ = reply.send(Ok(session.snapshot()));
        }
    }
}

/// Paired bounded [`HostClient`] and [`HostInbox`] constructor and container for queued UI execution.
#[derive(Debug)]
pub struct QueuedDocumentHost {
    client: HostClient,
    inbox: HostInbox,
}

impl QueuedDocumentHost {
    /// Creates a paired `(HostClient, HostInbox)` backed by a bounded `sync_channel(capacity)`.
    #[must_use]
    pub fn pair(capacity: usize) -> (HostClient, HostInbox) {
        Self::with_timeout(capacity, DEFAULT_HOST_REPLY_TIMEOUT)
    }

    /// Creates a paired `(HostClient, HostInbox)` with explicit queue `capacity` and `reply_timeout`.
    #[must_use]
    pub fn with_timeout(capacity: usize, reply_timeout: Duration) -> (HostClient, HostInbox) {
        let bounded = capacity.clamp(1, MAX_HOST_QUEUE_CAPACITY);
        let (tx, rx) = mpsc::sync_channel(bounded);
        let client = HostClient {
            tx,
            reply_timeout: reply_timeout.max(Duration::from_millis(1)),
        };
        let inbox = HostInbox {
            rx,
            max_drain_per_tick: MAX_DRAIN_PER_TICK,
        };
        (client, inbox)
    }

    /// Creates a [`QueuedDocumentHost`] wrapper with bounded `capacity`.
    #[must_use]
    pub fn new(capacity: usize) -> Self {
        let (client, inbox) = Self::pair(capacity);
        Self { client, inbox }
    }

    /// Creates a [`QueuedDocumentHost`] wrapper using [`DEFAULT_HOST_QUEUE_CAPACITY`].
    #[must_use]
    pub fn with_default_capacity() -> Self {
        Self::new(DEFAULT_HOST_QUEUE_CAPACITY)
    }

    /// Returns a cloned [`HostClient`].
    #[must_use]
    pub fn client(&self) -> HostClient {
        self.client.clone()
    }

    /// Returns a mutable reference to the [`HostInbox`].
    pub fn inbox_mut(&mut self) -> &mut HostInbox {
        &mut self.inbox
    }

    /// Consumes this wrapper and returns `(HostClient, HostInbox)`.
    #[must_use]
    pub fn into_parts(self) -> (HostClient, HostInbox) {
        (self.client, self.inbox)
    }
}

impl Default for QueuedDocumentHost {
    fn default() -> Self {
        Self::with_default_capacity()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use rocx_contracts::CommandId;
    use serde_json::json;

    use crate::commands::CommandRequest;
    use crate::error::CommandError;
    use crate::limits::MAX_DRAIN_PER_TICK;
    use crate::session::{EditorSession, SessionConfig};

    use super::{DocumentHost, HeadlessDocumentHost, HostClient, QueuedDocumentHost};

    #[test]
    fn host_client_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync + Clone>() {}
        assert_send_sync::<HostClient>();
    }

    #[test]
    fn headless_document_host_executes_synchronously() {
        let session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let mut host = HeadlessDocumentHost::new(session);
        let insert_cmd = CommandId::new("edit.insertText").unwrap();
        assert!(host.can_execute(&insert_cmd).unwrap().enabled);
        let outcome = host
            .execute(CommandRequest::new(
                insert_cmd,
                json!({ "text": "Sync ok" }),
            ))
            .unwrap();
        assert_eq!(outcome.snapshot.word_count, 2);
        assert_eq!(host.snapshot().word_count, 2);
        assert_eq!(host.session().snapshot().word_count, 2);
    }

    #[test]
    fn queued_document_host_executes_from_worker_thread_into_session() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let (client, mut inbox) = QueuedDocumentHost::pair(8);

        let worker_client = client.clone();
        let handle = std::thread::spawn(move || {
            let cmd = CommandId::new("edit.insertText").unwrap();
            let out = worker_client
                .send_command(CommandRequest::new(cmd, json!({ "text": "Hello host" })))?;
            let can = worker_client.can_execute(&CommandId::new("text.bold").unwrap())?;
            let snap = worker_client.snapshot()?;
            Ok::<_, CommandError>((out, can, snap))
        });

        let mut drained = 0usize;
        for _ in 0..100 {
            drained += inbox.drain_on_main_thread(&mut session);
            if drained >= 3 {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }

        let (outcome, can_bold, snap) = handle.join().unwrap().expect("worker replies");
        assert!(outcome.changed);
        assert_eq!(outcome.snapshot.word_count, 2);
        assert!(can_bold.enabled);
        assert_eq!(snap.word_count, 2);
        assert_eq!(session.snapshot().word_count, 2);
    }

    #[test]
    fn queued_host_enforces_tick_cap_timeout_and_closed_inbox() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let (client, mut inbox) = QueuedDocumentHost::with_timeout(128, Duration::from_millis(40));

        // Queue MAX_DRAIN_PER_TICK + 5 requests across worker threads and verify bounded tick drain.
        let total = MAX_DRAIN_PER_TICK + 5;
        let mut handles = Vec::with_capacity(total);
        for _ in 0..total {
            let c = client.clone();
            handles.push(std::thread::spawn(move || {
                c.can_execute(&CommandId::new("doc.wordCount").unwrap())
            }));
        }

        // Wait briefly for worker threads to enqueue into bounded channel.
        let mut first_tick = 0usize;
        for _ in 0..50 {
            first_tick = inbox.drain_on_main_thread(&mut session);
            if first_tick > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(first_tick <= MAX_DRAIN_PER_TICK);

        let mut total_drained = first_tick;
        for _ in 0..100 {
            if total_drained >= total {
                break;
            }
            total_drained += inbox.drain_on_main_thread(&mut session);
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(total_drained, total);
        for h in handles {
            assert!(h.join().unwrap().unwrap().enabled);
        }

        // Unpumped inbox times out cleanly without hanging.
        let timeout_err = client
            .snapshot()
            .expect_err("unpumped inbox must time out cleanly");
        assert!(matches!(timeout_err, CommandError::InternalError(_)));

        // Dropped inbox fails immediately with channel-closed error.
        drop(inbox);
        let closed_err = client
            .send_command(CommandRequest::new(
                CommandId::new("doc.wordCount").unwrap(),
                json!({}),
            ))
            .expect_err("dropped inbox must fail cleanly");
        assert!(matches!(closed_err, CommandError::InternalError(_)));
    }
}
