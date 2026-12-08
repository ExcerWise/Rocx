//! Authenticated `127.0.0.1` loopback control server, bounded framing, and replay guard.

use std::collections::{BTreeSet, VecDeque};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::net::{IpAddr, Ipv4Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use rocx_contracts::{CommandId, ControlErrorCode, EngineError, ResourceLimits};
use rocx_control_key::{ControlKeyGuard, read_control_key, validate_control_target};
use rocx_store::StoreRejection;
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::commands::{
    CommandMeta, CommandOutcome, CommandRequest, builtin_registry, obj_or_empty,
    validate_json_depth,
};
use crate::error::CommandError;
use crate::host::HostClient;
use crate::limits::{
    MAX_COMMAND_PARAMS_DEPTH, MAX_CONTROL_CONNECTIONS, MAX_REQUEST_ID_BYTES, MAX_SEEN_REQUEST_IDS,
};
use crate::session::SessionSnapshot;

const READ_POLL_CHUNK: Duration = Duration::from_millis(25);
const ACCEPT_POLL_SLEEP: Duration = Duration::from_millis(10);
const CLIENT_IO_TIMEOUT: Duration = Duration::from_secs(30);
const SOCKET_READ_BUF_BYTES: usize = 8 * 1024;
const MAX_REUSED_LINE_CAP_BYTES: usize = 64 * 1024;

/// Configuration for [`ControlServer::start_with_client`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlServerConfig {
    /// Bind host string validated strictly against `"127.0.0.1"` or `"localhost"`.
    pub bind_host: String,
    /// TCP port to bind on `127.0.0.1` (`0` selects an OS-assigned ephemeral port).
    pub bind_port: u16,
    /// Profile directory holding the per-instance `control-key.<instance_id>` file.
    pub profile_dir: PathBuf,
    /// Instance identifier used in the `control-key.<instance_id>` filename.
    pub instance_id: String,
    /// Maximum duration an unauthenticated client may remain idle before closing.
    pub auth_timeout: Duration,
    /// Maximum line length in bytes accepted by the line-delimited JSON protocol (`<= 1 MiB`).
    pub max_line_bytes: usize,
    /// Maximum number of concurrent TCP control connections (`<= 16`).
    pub max_connections: usize,
}

impl Default for ControlServerConfig {
    fn default() -> Self {
        Self {
            bind_host: "127.0.0.1".to_owned(),
            bind_port: 0,
            profile_dir: std::env::temp_dir().join("rust-docx-control"),
            instance_id: "default".to_owned(),
            auth_timeout: Duration::from_secs(30),
            max_line_bytes: ResourceLimits::DEFAULT.max_control_line_bytes,
            max_connections: MAX_CONTROL_CONNECTIONS,
        }
    }
}

/// Owned command availability payload returned over the JSON control wire protocol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemoteCanExecuteState {
    /// `true` when the command may execute against the current session state.
    pub enabled: bool,
    /// `true` when a toggle/choice command reflects an active state.
    pub active: bool,
    /// Optional `rocx-i18n` disabled-reason localization key.
    pub reason_key: Option<String>,
    /// Localized disabled reason (`""` when enabled).
    pub reason: String,
}

/// Line-delimited JSON response envelope emitted by [`ControlServer`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ControlResponse {
    /// `true` when the operation succeeded.
    pub ok: bool,
    /// Stable [`ControlErrorCode`] when `ok == false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<ControlErrorCode>,
    /// Human-readable error message when `ok == false`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// JSON result payload when `ok == true`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
}

impl ControlResponse {
    fn ok(result: serde_json::Value) -> Self {
        Self {
            ok: true,
            code: None,
            error: None,
            result: Some(result),
        }
    }

    fn err(code: ControlErrorCode, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            code: Some(code),
            error: Some(message.into()),
            result: None,
        }
    }

    fn from_command_error(err: &CommandError) -> Self {
        Self::err(err.control_error_code(), err.to_string())
    }
}

#[derive(Debug, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum ControlWireRequest {
    Auth {
        key: String,
    },
    Execute {
        command: CommandId,
        #[serde(default)]
        params: serde_json::Value,
        #[serde(default)]
        request_id: Option<String>,
    },
    CanExecute {
        command: CommandId,
    },
    Snapshot,
}

#[derive(Debug)]
struct SeenRequestIds {
    order: VecDeque<String>,
    set: BTreeSet<String>,
    cap: usize,
}

impl SeenRequestIds {
    fn new(cap: usize) -> Self {
        Self {
            order: VecDeque::with_capacity(cap.min(MAX_SEEN_REQUEST_IDS)),
            set: BTreeSet::new(),
            cap: cap.max(1),
        }
    }

    fn check_and_insert(&mut self, request_id: String) -> bool {
        if self.set.contains(&request_id) {
            return false;
        }
        if self.order.len() >= self.cap
            && let Some(oldest) = self.order.pop_front()
        {
            self.set.remove(&oldest);
        }
        self.order.push_back(request_id.clone());
        self.set.insert(request_id);
        true
    }
}

#[derive(Debug)]
struct ConnectionPool {
    active: Mutex<usize>,
    max: usize,
}

impl ConnectionPool {
    fn new(max: usize) -> Self {
        Self {
            active: Mutex::new(0),
            max,
        }
    }

    fn try_acquire(self: &Arc<Self>) -> Option<ConnectionSlotGuard> {
        let mut active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        if *active >= self.max {
            return None;
        }
        *active += 1;
        Some(ConnectionSlotGuard {
            pool: Arc::clone(self),
        })
    }
}

struct ConnectionSlotGuard {
    pool: Arc<ConnectionPool>,
}

impl Drop for ConnectionSlotGuard {
    fn drop(&mut self) {
        let mut active = self
            .pool
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        *active = active.saturating_sub(1);
    }
}

struct ServerContext {
    key_hex: String,
    client: HostClient,
    seen_ids: Mutex<SeenRequestIds>,
    pool: Arc<ConnectionPool>,
    shutdown: AtomicBool,
    auth_timeout: Duration,
    max_line_bytes: usize,
}

/// Loopback-only authenticated control server bridging requests to a [`HostClient`].
pub struct ControlServer {
    local_addr: SocketAddr,
    key_path: PathBuf,
    ctx: Arc<ServerContext>,
    key_guard: Option<ControlKeyGuard>,
    accept_thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for ControlServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlServer")
            .field("local_addr", &self.local_addr)
            .field("key_path", &self.key_path)
            .finish_non_exhaustive()
    }
}

impl ControlServer {
    /// Validates `config`, creates the `control-key.*` file, binds `127.0.0.1`, and starts accepting.
    pub fn start_with_client(
        config: ControlServerConfig,
        client: HostClient,
    ) -> Result<Self, CommandError> {
        validate_server_config(&config)?;

        let bind_addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, config.bind_port);
        let listener = TcpListener::bind(bind_addr).map_err(|err| {
            CommandError::InternalError(format!("failed to bind {bind_addr}: {err}"))
        })?;
        listener.set_nonblocking(true).map_err(|err| {
            CommandError::InternalError(format!("failed to configure control listener: {err}"))
        })?;
        let local_addr = listener.local_addr().map_err(|err| {
            CommandError::InternalError(format!("failed to read control listener addr: {err}"))
        })?;

        let key_guard = ControlKeyGuard::create(&config.profile_dir, &config.instance_id)
            .map_err(|err| CommandError::BadRequest(err.to_string()))?;
        let key_path = key_guard.path().to_path_buf();
        let key_hex = key_guard.key_hex().to_owned();

        let ctx = Arc::new(ServerContext {
            key_hex,
            client,
            seen_ids: Mutex::new(SeenRequestIds::new(MAX_SEEN_REQUEST_IDS)),
            pool: Arc::new(ConnectionPool::new(config.max_connections)),
            shutdown: AtomicBool::new(false),
            auth_timeout: config.auth_timeout,
            max_line_bytes: config.max_line_bytes,
        });

        let thread_ctx = Arc::clone(&ctx);
        let accept_thread = thread::Builder::new()
            .name("rust-docx-control-accept".to_owned())
            .spawn(move || run_accept_loop(listener, thread_ctx))
            .map_err(|err| {
                CommandError::InternalError(format!("failed to spawn control accept thread: {err}"))
            })?;

        Ok(Self {
            local_addr,
            key_path,
            ctx,
            key_guard: Some(key_guard),
            accept_thread: Some(accept_thread),
        })
    }

    /// Returns the bound `127.0.0.1` socket address.
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Returns the filesystem path to the active `control-key.<instance_id>` file.
    #[must_use]
    pub fn key_path(&self) -> &Path {
        &self.key_path
    }

    /// Gracefully stops the accept loop, joins worker threads, and removes the key file.
    pub fn stop(&mut self) {
        self.ctx.shutdown.store(true, Ordering::Release);
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
        let _ = self.key_guard.take();
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn validate_server_config(config: &ControlServerConfig) -> Result<(), CommandError> {
    validate_control_target(&config.bind_host)
        .map_err(|err| CommandError::Engine(EngineError::SecurityViolation(err.to_string())))?;

    let max_cap = ResourceLimits::DEFAULT.max_control_line_bytes;
    if config.max_line_bytes == 0 || config.max_line_bytes > max_cap {
        return Err(CommandError::BadRequest(format!(
            "max_line_bytes must be within 1..={max_cap}, got {}",
            config.max_line_bytes
        )));
    }
    if config.max_connections == 0 || config.max_connections > MAX_CONTROL_CONNECTIONS {
        return Err(CommandError::BadRequest(format!(
            "max_connections must be within 1..={MAX_CONTROL_CONNECTIONS}, got {}",
            config.max_connections
        )));
    }
    if config.auth_timeout.is_zero() {
        return Err(CommandError::BadRequest(
            "auth_timeout must be greater than zero".to_owned(),
        ));
    }
    Ok(())
}

fn run_accept_loop(listener: TcpListener, ctx: Arc<ServerContext>) {
    let mut workers: Vec<JoinHandle<()>> = Vec::new();

    while !ctx.shutdown.load(Ordering::Acquire) {
        reap_finished_workers(&mut workers);
        match listener.accept() {
            Ok((stream, _peer)) => {
                if ctx.shutdown.load(Ordering::Acquire) {
                    break;
                }
                if let Some(slot) = ctx.pool.try_acquire() {
                    let worker_ctx = Arc::clone(&ctx);
                    if let Ok(handle) = thread::Builder::new()
                        .name("rust-docx-control-conn".to_owned())
                        .spawn(move || handle_connection(stream, slot, worker_ctx))
                    {
                        workers.push(handle);
                    }
                } else {
                    reject_saturated_connection(stream);
                }
            }
            Err(err) if err.kind() == ErrorKind::WouldBlock => {
                thread::sleep(ACCEPT_POLL_SLEEP);
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(_) => break,
        }
    }

    for handle in workers {
        let _ = handle.join();
    }
}

fn reap_finished_workers(workers: &mut Vec<JoinHandle<()>>) {
    let mut idx = 0;
    while idx < workers.len() {
        if workers[idx].is_finished() {
            let handle = workers.swap_remove(idx);
            let _ = handle.join();
        } else {
            idx += 1;
        }
    }
}

fn reject_saturated_connection(mut stream: TcpStream) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_write_timeout(Some(Duration::from_millis(50)));
    let resp = ControlResponse::err(
        ControlErrorCode::Rejected,
        "maximum concurrent control connections reached",
    );
    let _ = write_response_line(&mut stream, &resp);
    let _ = stream.shutdown(Shutdown::Write);
}

fn handle_connection(stream: TcpStream, _slot: ConnectionSlotGuard, ctx: Arc<ServerContext>) {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::with_capacity(SOCKET_READ_BUF_BYTES, stream);

    if authenticate_connection(&mut reader, &ctx) {
        process_authenticated_requests(&mut reader, &ctx);
    }
}

fn authenticate_connection(reader: &mut BufReader<TcpStream>, ctx: &ServerContext) -> bool {
    let deadline = Instant::now() + ctx.auth_timeout;
    loop {
        match read_bounded_line(
            reader,
            ctx.max_line_bytes,
            Some(deadline),
            Some(&ctx.shutdown),
        ) {
            ReadLineOutcome::Line(bytes) => {
                match serde_json::from_slice::<ControlWireRequest>(&bytes) {
                    Ok(ControlWireRequest::Auth { key }) => {
                        if constant_time_eq_key(key.as_bytes(), ctx.key_hex.as_bytes()) {
                            let ok = ControlResponse::ok(json!({ "authenticated": true }));
                            return write_response_line(reader.get_mut(), &ok).is_ok();
                        }
                        let err = ControlResponse::err(
                            ControlErrorCode::Unauthorized,
                            "invalid control key",
                        );
                        let _ = write_response_line(reader.get_mut(), &err);
                        let _ = reader.get_ref().shutdown(Shutdown::Write);
                        return false;
                    }
                    Ok(_) => {
                        let err = ControlResponse::err(
                            ControlErrorCode::Unauthorized,
                            "connection must authenticate first",
                        );
                        let _ = write_response_line(reader.get_mut(), &err);
                        let _ = reader.get_ref().shutdown(Shutdown::Write);
                        return false;
                    }
                    Err(parse_err) => {
                        let err = ControlResponse::err(
                            ControlErrorCode::BadRequest,
                            format!("malformed control auth request: {parse_err}"),
                        );
                        if write_response_line(reader.get_mut(), &err).is_err() {
                            return false;
                        }
                    }
                }
            }
            ReadLineOutcome::PayloadTooLarge => {
                send_payload_too_large_and_shutdown(reader.get_mut(), ctx.max_line_bytes);
                return false;
            }
            ReadLineOutcome::Timeout => {
                let err = ControlResponse::err(
                    ControlErrorCode::Unauthorized,
                    "authentication timed out",
                );
                let _ = write_response_line(reader.get_mut(), &err);
                let _ = reader.get_ref().shutdown(Shutdown::Write);
                return false;
            }
            ReadLineOutcome::Eof | ReadLineOutcome::Shutdown | ReadLineOutcome::Io => {
                return false;
            }
        }
    }
}

fn process_authenticated_requests(reader: &mut BufReader<TcpStream>, ctx: &ServerContext) {
    let mut line_buf = Vec::new();
    while !ctx.shutdown.load(Ordering::Acquire) {
        if line_buf.capacity() > MAX_REUSED_LINE_CAP_BYTES {
            line_buf = Vec::new();
        }
        match read_bounded_line_into(
            reader,
            &mut line_buf,
            ctx.max_line_bytes,
            None,
            Some(&ctx.shutdown),
        ) {
            ReadLineOutcome::Line(_) => {
                let resp = match serde_json::from_slice::<ControlWireRequest>(&line_buf) {
                    Ok(req) => dispatch_wire_request(req, ctx),
                    Err(err) => ControlResponse::err(
                        ControlErrorCode::BadRequest,
                        format!("malformed control request: {err}"),
                    ),
                };
                if write_response_line(reader.get_mut(), &resp).is_err() {
                    break;
                }
            }
            ReadLineOutcome::PayloadTooLarge => {
                send_payload_too_large_and_shutdown(reader.get_mut(), ctx.max_line_bytes);
                break;
            }
            ReadLineOutcome::Eof
            | ReadLineOutcome::Shutdown
            | ReadLineOutcome::Timeout
            | ReadLineOutcome::Io => break,
        }
    }
}

fn send_payload_too_large_and_shutdown(stream: &mut TcpStream, max_line_bytes: usize) {
    let err = ControlResponse::err(
        ControlErrorCode::PayloadTooLarge,
        format!("control request line exceeds {max_line_bytes} byte limit"),
    );
    let _ = write_response_line(stream, &err);
    let _ = stream.shutdown(Shutdown::Write);
}

fn dispatch_wire_request(req: ControlWireRequest, ctx: &ServerContext) -> ControlResponse {
    match req {
        ControlWireRequest::Auth { key } => {
            if constant_time_eq_key(key.as_bytes(), ctx.key_hex.as_bytes()) {
                ControlResponse::ok(json!({ "authenticated": true }))
            } else {
                ControlResponse::err(ControlErrorCode::Unauthorized, "invalid control key")
            }
        }
        ControlWireRequest::Execute {
            command,
            params,
            request_id,
        } => dispatch_execute(command, params, request_id, ctx),
        ControlWireRequest::CanExecute { command } => match ctx.client.can_execute(&command) {
            Ok(state) => serialize_ok_payload(&state),
            Err(err) => ControlResponse::from_command_error(&err),
        },
        ControlWireRequest::Snapshot => match ctx.client.snapshot() {
            Ok(snap) => serialize_ok_payload(&snap),
            Err(err) => ControlResponse::from_command_error(&err),
        },
    }
}

fn dispatch_execute(
    command: CommandId,
    params: serde_json::Value,
    request_id: Option<String>,
    ctx: &ServerContext,
) -> ControlResponse {
    let registry = builtin_registry();
    let Some(meta) = registry.meta(command.as_str()) else {
        return ControlResponse::err(
            ControlErrorCode::UnknownCommand,
            format!("unknown command: {command}"),
        );
    };
    if let Err(err) = validate_json_depth(&params, MAX_COMMAND_PARAMS_DEPTH) {
        return ControlResponse::from_command_error(&err);
    }
    if let Err(err) = obj_or_empty(&params) {
        return ControlResponse::from_command_error(&err);
    }

    if let Some(ref req_id) = request_id {
        if let Err(err) = validate_request_id(req_id) {
            return ControlResponse::from_command_error(&err);
        }
        if is_non_idempotent_command(command.as_str(), meta) {
            let mut seen = ctx.seen_ids.lock().unwrap_or_else(PoisonError::into_inner);
            if !seen.check_and_insert(req_id.clone()) {
                return ControlResponse::err(
                    ControlErrorCode::Rejected,
                    format!("duplicate mutating request_id `{req_id}` rejected"),
                );
            }
        }
    }

    let cmd_req = CommandRequest {
        command,
        params,
        request_id,
    };
    match ctx.client.send_command(cmd_req) {
        Ok(outcome) => serialize_ok_payload(&outcome),
        Err(err) => ControlResponse::from_command_error(&err),
    }
}

fn serialize_ok_payload<T: Serialize>(value: &T) -> ControlResponse {
    match serde_json::to_value(value) {
        Ok(val) => ControlResponse::ok(val),
        Err(err) => ControlResponse::err(
            ControlErrorCode::InternalError,
            format!("control response serialization failure: {err}"),
        ),
    }
}

fn validate_request_id(id: &str) -> Result<(), CommandError> {
    if id.is_empty()
        || id.len() > MAX_REQUEST_ID_BYTES
        || id.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(CommandError::BadRequest(
            "invalid control request_id".to_owned(),
        ));
    }
    Ok(())
}

/// Returns `true` when executing `id` is non-idempotent and should be replay-protected by
/// [`ControlServer`] when a `request_id` is supplied.
///
/// Covers every command with `meta.mutates_document == true` as well as session-, disk-,
/// viewport-, or version-mutating commands outside the pure read-only query allowlist.
#[must_use]
pub fn is_non_idempotent_command(id: &str, meta: &CommandMeta) -> bool {
    if meta.mutates_document {
        return true;
    }
    !matches!(
        id,
        "doc.find"
            | "doc.wordCount"
            | "doc.getText"
            | "doc.getParagraphs"
            | "doc.getTables"
            | "doc.getOutline"
            | "doc.getSelection"
            | "doc.getProperties"
            | "doc.listCommands"
            | "doc.listObjects"
            | "doc.crossReferenceTargets"
            | "font.capabilities"
            | "section.listPresets"
            | "style.list"
            | "style.get"
            | "list.listStyles"
            | "proof.checkDocument"
            | "proof.suggestionsAtCaret"
            | "proof.listDictionaries"
            | "proof.listCustomWords"
            | "proof.getGrammarConfig"
            | "proof.getHyphenation"
            | "proof.thesaurusLookup"
            | "review.listChanges"
            | "comment.listThreads"
            | "version.list"
            | "bibliography.listSources"
            | "master.listSubDocuments"
            | "headerFooter.state"
            | "file.inspectExportLoss"
            | "print.listPrinters"
            | "print.planJob"
            | "privacy.auditMetadata"
            | "redact.listMarks"
    )
}

fn constant_time_eq_key(provided: &[u8], expected: &[u8]) -> bool {
    let mut diff = usize::from(provided.len() != expected.len());
    for (idx, &eb) in expected.iter().enumerate() {
        let pb = provided.get(idx).copied().unwrap_or(0);
        diff |= usize::from(pb ^ eb);
    }
    diff == 0
}

fn write_response_line(stream: &mut TcpStream, resp: &ControlResponse) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(resp).map_err(std::io::Error::other)?;
    line.push(b'\n');
    stream.write_all(&line)?;
    stream.flush()
}

enum ReadLineOutcome {
    Line(Vec<u8>),
    PayloadTooLarge,
    Timeout,
    Eof,
    Shutdown,
    Io,
}

enum ChunkScan {
    CompleteLine(usize),
    Continue(usize),
    TooLarge(usize),
}

fn scan_line_chunk(chunk: &[u8], current_len: usize, max_line_bytes: usize) -> ChunkScan {
    if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
        if current_len.saturating_add(pos) > max_line_bytes {
            return ChunkScan::TooLarge(pos + 1);
        }
        return ChunkScan::CompleteLine(pos);
    }
    if current_len.saturating_add(chunk.len()) > max_line_bytes {
        return ChunkScan::TooLarge(chunk.len());
    }
    ChunkScan::Continue(chunk.len())
}

fn configure_poll_timeout(stream: &TcpStream, deadline: Option<Instant>) -> Option<bool> {
    match deadline {
        Some(dl) => {
            let rem = dl.saturating_duration_since(Instant::now());
            if rem.is_zero() {
                return None;
            }
            let _ = stream.set_read_timeout(Some(rem.min(READ_POLL_CHUNK)));
            Some(true)
        }
        None => {
            let _ = stream.set_read_timeout(Some(READ_POLL_CHUNK));
            Some(false)
        }
    }
}

fn read_bounded_line(
    reader: &mut BufReader<TcpStream>,
    max_line_bytes: usize,
    deadline: Option<Instant>,
    shutdown: Option<&AtomicBool>,
) -> ReadLineOutcome {
    let mut buf = Vec::new();
    match read_bounded_line_into(reader, &mut buf, max_line_bytes, deadline, shutdown) {
        ReadLineOutcome::Line(_) => ReadLineOutcome::Line(buf),
        other => other,
    }
}

fn read_bounded_line_into(
    reader: &mut BufReader<TcpStream>,
    buf: &mut Vec<u8>,
    max_line_bytes: usize,
    deadline: Option<Instant>,
    shutdown: Option<&AtomicBool>,
) -> ReadLineOutcome {
    buf.clear();
    loop {
        if shutdown.is_some_and(|flag| flag.load(Ordering::Acquire)) {
            return ReadLineOutcome::Shutdown;
        }
        if configure_poll_timeout(reader.get_ref(), deadline).is_none() {
            return ReadLineOutcome::Timeout;
        }
        match reader.fill_buf() {
            Ok([]) => {
                return if buf.is_empty() {
                    ReadLineOutcome::Eof
                } else {
                    ReadLineOutcome::Line(Vec::new())
                };
            }
            Ok(chunk) => match scan_line_chunk(chunk, buf.len(), max_line_bytes) {
                ChunkScan::CompleteLine(pos) => {
                    buf.extend_from_slice(&chunk[..pos]);
                    reader.consume(pos + 1);
                    if buf.last() == Some(&b'\r') {
                        buf.pop();
                    }
                    return ReadLineOutcome::Line(Vec::new());
                }
                ChunkScan::Continue(len) => {
                    buf.extend_from_slice(chunk);
                    reader.consume(len);
                }
                ChunkScan::TooLarge(consume_len) => {
                    reader.consume(consume_len);
                    return ReadLineOutcome::PayloadTooLarge;
                }
            },
            Err(err) if matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(err) if err.kind() == ErrorKind::Interrupted => {}
            Err(_) => return ReadLineOutcome::Io,
        }
    }
}

/// Synchronous line-delimited JSON client for [`ControlServer`].
#[derive(Debug)]
pub struct ControlClient {
    reader: BufReader<TcpStream>,
    max_line_bytes: usize,
    closed: bool,
}

impl ControlClient {
    /// Connects to `addr` on `127.0.0.1` without authenticating.
    pub fn connect_unauthenticated(addr: SocketAddr) -> Result<Self, CommandError> {
        if addr.ip() != IpAddr::V4(Ipv4Addr::LOCALHOST) {
            return Err(CommandError::Engine(EngineError::SecurityViolation(
                format!("control client only connects to 127.0.0.1, got {addr}"),
            )));
        }
        let stream = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|err| {
            CommandError::InternalError(format!("failed to connect to {addr}: {err}"))
        })?;
        let _ = stream.set_write_timeout(Some(CLIENT_IO_TIMEOUT));
        Ok(Self {
            reader: BufReader::with_capacity(SOCKET_READ_BUF_BYTES, stream),
            max_line_bytes: ResourceLimits::DEFAULT.max_control_line_bytes,
            closed: false,
        })
    }

    /// Connects to `addr` and authenticates using the provided 64-hex `key_hex`.
    pub fn connect_with_key(addr: SocketAddr, key_hex: &str) -> Result<Self, CommandError> {
        let mut client = Self::connect_unauthenticated(addr)?;
        client.authenticate(key_hex)?;
        Ok(client)
    }

    /// Connects to `addr` and authenticates using the key read from `profile_dir/control-key.<instance_id>`.
    pub fn connect_from_profile(
        addr: SocketAddr,
        profile_dir: &Path,
        instance_id: &str,
    ) -> Result<Self, CommandError> {
        let key_hex = read_control_key(profile_dir, instance_id)
            .map_err(|err| CommandError::Unauthorized(err.to_string()))?;
        Self::connect_with_key(addr, &key_hex)
    }

    /// Authenticates an unauthenticated connection with `key_hex`.
    pub fn authenticate(&mut self, key_hex: &str) -> Result<(), CommandError> {
        let payload = serde_json::to_string(&json!({ "op": "auth", "key": key_hex }))?;
        let resp = self.raw_line(&payload)?;
        response_to_result(resp)?;
        Ok(())
    }

    /// Dispatches a [`CommandRequest`] and returns its [`CommandOutcome`].
    pub fn execute(&mut self, req: CommandRequest) -> Result<CommandOutcome, CommandError> {
        let payload = serde_json::to_string(&json!({
            "op": "execute",
            "command": req.command,
            "params": req.params,
            "request_id": req.request_id,
        }))?;
        let resp = self.raw_line(&payload)?;
        let val = response_to_result(resp)?;
        serde_json::from_value(val)
            .map_err(|err| CommandError::InternalError(format!("invalid outcome JSON: {err}")))
    }

    /// Queries command availability over the control connection.
    pub fn can_execute(
        &mut self,
        command: &CommandId,
    ) -> Result<RemoteCanExecuteState, CommandError> {
        let payload = serde_json::to_string(&json!({
            "op": "can_execute",
            "command": command,
        }))?;
        let resp = self.raw_line(&payload)?;
        let val = response_to_result(resp)?;
        serde_json::from_value(val)
            .map_err(|err| CommandError::InternalError(format!("invalid state JSON: {err}")))
    }

    /// Queries the current [`SessionSnapshot`] over the control connection.
    pub fn snapshot(&mut self) -> Result<SessionSnapshot, CommandError> {
        let resp = self.raw_line(r#"{"op":"snapshot"}"#)?;
        let val = response_to_result(resp)?;
        serde_json::from_value(val)
            .map_err(|err| CommandError::InternalError(format!("invalid snapshot JSON: {err}")))
    }

    /// Sends one raw JSON line and parses the returned [`ControlResponse`].
    pub fn raw_line(&mut self, line: &str) -> Result<ControlResponse, CommandError> {
        if self.closed {
            return Err(CommandError::InternalError(
                "control connection is closed".to_owned(),
            ));
        }

        let write_res = {
            let stream = self.reader.get_mut();
            let mut res = stream.write_all(line.as_bytes());
            if res.is_ok() && !line.ends_with('\n') {
                res = stream.write_all(b"\n");
            }
            if res.is_ok() {
                res = stream.flush();
            }
            res
        };

        let deadline = Instant::now() + CLIENT_IO_TIMEOUT;
        match read_bounded_line(&mut self.reader, self.max_line_bytes, Some(deadline), None) {
            ReadLineOutcome::Line(bytes) => {
                let resp: ControlResponse = serde_json::from_slice(&bytes).map_err(|err| {
                    CommandError::InternalError(format!("invalid control response JSON: {err}"))
                })?;
                if matches!(
                    resp.code,
                    Some(ControlErrorCode::PayloadTooLarge | ControlErrorCode::Unauthorized)
                ) {
                    self.mark_closed();
                }
                Ok(resp)
            }
            ReadLineOutcome::PayloadTooLarge => {
                self.mark_closed();
                Err(CommandError::PayloadTooLarge(
                    "control server response exceeded max_line_bytes".to_owned(),
                ))
            }
            ReadLineOutcome::Timeout => {
                self.mark_closed();
                Err(CommandError::InternalError(
                    "timed out waiting for control response".to_owned(),
                ))
            }
            ReadLineOutcome::Eof | ReadLineOutcome::Shutdown | ReadLineOutcome::Io => {
                self.mark_closed();
                if let Err(err) = write_res {
                    Err(CommandError::InternalError(format!(
                        "control socket write failed: {err}"
                    )))
                } else {
                    Err(CommandError::InternalError(
                        "control connection closed by server".to_owned(),
                    ))
                }
            }
        }
    }

    fn mark_closed(&mut self) {
        self.closed = true;
        let _ = self.reader.get_ref().shutdown(Shutdown::Both);
    }
}

fn response_to_result(resp: ControlResponse) -> Result<serde_json::Value, CommandError> {
    if resp.ok {
        return Ok(resp.result.unwrap_or(serde_json::Value::Null));
    }
    let msg = resp
        .error
        .unwrap_or_else(|| "control request failed".to_owned());
    match resp.code.unwrap_or(ControlErrorCode::InternalError) {
        ControlErrorCode::Unauthorized => Err(CommandError::Unauthorized(msg)),
        ControlErrorCode::BadRequest => Err(CommandError::BadRequest(msg)),
        ControlErrorCode::PayloadTooLarge => Err(CommandError::PayloadTooLarge(msg)),
        ControlErrorCode::UnknownCommand => Err(CommandError::UnknownCommand(msg)),
        ControlErrorCode::Rejected => Err(CommandError::Rejected(
            StoreRejection::InvalidOperation(msg),
        )),
        ControlErrorCode::InternalError => Err(CommandError::InternalError(msg)),
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use rocx_contracts::{CommandId, ControlErrorCode, ResourceLimits};
    use serde_json::json;

    use crate::commands::CommandRequest;
    use crate::host::QueuedDocumentHost;
    use crate::limits::{MAX_CONTROL_CONNECTIONS, MAX_SEEN_REQUEST_IDS};
    use crate::session::{EditorSession, SessionConfig};

    use super::{ControlClient, ControlServer, ControlServerConfig, SeenRequestIds};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_ctrl_{prefix}_{}_{}",
                std::process::id(),
                seq
            ));
            std::fs::create_dir_all(&dir).expect("create temp dir");
            Self(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn spawn_session_pump(
        mut inbox: crate::host::HostInbox,
    ) -> (Arc<AtomicBool>, std::thread::JoinHandle<()>) {
        let running = Arc::new(AtomicBool::new(true));
        let running_pump = Arc::clone(&running);
        let handle = std::thread::spawn(move || {
            let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
            while running_pump.load(Ordering::Acquire) {
                if inbox.drain_on_main_thread(&mut session) == 0 {
                    thread_sleep_short();
                }
            }
        });
        (running, handle)
    }

    fn thread_sleep_short() {
        std::thread::sleep(Duration::from_millis(2));
    }

    #[test]
    fn control_server_enforces_127_0_0_1_auth_timeout_1mib_cap_and_non_replayed_mutations() {
        let profile = TempDirGuard::new("main");
        let (client, inbox) = QueuedDocumentHost::pair(16);

        // Non-loopback host and out-of-range limits rejected cleanly.
        for bad_host in ["0.0.0.0", "::1", "127.0.0.2", "192.168.1.5"] {
            let bad_cfg = ControlServerConfig {
                bind_host: bad_host.to_owned(),
                profile_dir: profile.path().to_path_buf(),
                ..ControlServerConfig::default()
            };
            assert!(
                ControlServer::start_with_client(bad_cfg, client.clone()).is_err(),
                "must reject bind_host `{bad_host}`"
            );
        }
        assert!(
            ControlServer::start_with_client(
                ControlServerConfig {
                    max_line_bytes: ResourceLimits::DEFAULT.max_control_line_bytes + 1,
                    profile_dir: profile.path().to_path_buf(),
                    ..ControlServerConfig::default()
                },
                client.clone()
            )
            .is_err()
        );
        assert!(
            ControlServer::start_with_client(
                ControlServerConfig {
                    max_connections: MAX_CONTROL_CONNECTIONS + 1,
                    profile_dir: profile.path().to_path_buf(),
                    ..ControlServerConfig::default()
                },
                client.clone()
            )
            .is_err()
        );

        let (running, pump_handle) = spawn_session_pump(inbox);

        let cfg = ControlServerConfig {
            bind_host: "127.0.0.1".to_owned(),
            bind_port: 0,
            profile_dir: profile.path().to_path_buf(),
            instance_id: "win-main".to_owned(),
            auth_timeout: Duration::from_millis(120),
            max_line_bytes: ResourceLimits::DEFAULT.max_control_line_bytes,
            max_connections: 8,
        };
        let key_path;
        {
            let server = ControlServer::start_with_client(cfg, client).expect("start server");
            key_path = server.key_path().to_path_buf();
            assert!(key_path.exists());
            let addr = server.local_addr();
            assert!(addr.ip().is_loopback());

            // Wrong key and unauthenticated command execution rejected with Unauthorized.
            let wrong_err = ControlClient::connect_with_key(addr, &"0".repeat(64))
                .expect_err("wrong key must fail");
            assert_eq!(
                wrong_err.control_error_code(),
                ControlErrorCode::Unauthorized
            );

            let mut unauthed =
                ControlClient::connect_unauthenticated(addr).expect("unauth connect");
            let unauth_exec = unauthed
                .execute(CommandRequest::new(
                    CommandId::new("doc.wordCount").unwrap(),
                    json!({}),
                ))
                .expect_err("unauthenticated execute must fail");
            assert_eq!(
                unauth_exec.control_error_code(),
                ControlErrorCode::Unauthorized
            );

            // Idle unauthenticated client closed after auth_timeout.
            let mut idle_client =
                ControlClient::connect_unauthenticated(addr).expect("raw connect");
            std::thread::sleep(Duration::from_millis(200));
            let idle_res = idle_client.raw_line(r#"{"op":"snapshot"}"#);
            assert!(
                idle_res.is_err()
                    || idle_res
                        .as_ref()
                        .is_ok_and(|r| r.code == Some(ControlErrorCode::Unauthorized))
            );

            // Valid profile key authenticates and executes doc.wordCount / can_execute / snapshot / edit.insertText.
            let mut authed = ControlClient::connect_from_profile(addr, profile.path(), "win-main")
                .expect("profile auth");
            assert!(
                authed
                    .can_execute(&CommandId::new("edit.insertText").unwrap())
                    .unwrap()
                    .enabled
            );
            assert_eq!(authed.snapshot().unwrap().word_count, 0);

            let wc_req = CommandRequest::new(CommandId::new("doc.wordCount").unwrap(), json!({}))
                .with_request_id("read-only-1");
            assert_eq!(authed.execute(wc_req.clone()).unwrap().data["words"], 0);
            // Read-only idempotent query may repeat the same request_id cleanly.
            assert_eq!(authed.execute(wc_req).unwrap().data["words"], 0);

            // Duplicate mutating request_id is rejected without double-applying edits.
            let ins_req = CommandRequest::new(
                CommandId::new("edit.insertText").unwrap(),
                json!({ "text": "One " }),
            )
            .with_request_id("req-ins-1");
            let first = authed.execute(ins_req.clone()).expect("first mutation");
            assert_eq!(first.snapshot.word_count, 1);

            let replay_err = authed
                .execute(ins_req)
                .expect_err("duplicate request_id must be rejected");
            assert_eq!(replay_err.control_error_code(), ControlErrorCode::Rejected);

            let wc_after = authed
                .execute(CommandRequest::new(
                    CommandId::new("doc.wordCount").unwrap(),
                    json!({}),
                ))
                .expect("wordCount after replay check");
            assert_eq!(wc_after.data["words"], 1);

            // > 1 MiB line rejected with PayloadTooLarge before unbounded allocation.
            let oversized = "x".repeat(ResourceLimits::DEFAULT.max_control_line_bytes + 64);
            let big_resp = authed
                .raw_line(&oversized)
                .expect("server returns PayloadTooLarge JSON frame");
            assert!(!big_resp.ok);
            assert_eq!(big_resp.code, Some(ControlErrorCode::PayloadTooLarge));
        }

        assert!(
            !key_path.exists(),
            "control-key file must be removed on Drop"
        );
        running.store(false, Ordering::Release);
        pump_handle.join().unwrap();
    }

    #[test]
    fn control_server_bounds_connections_and_stops_promptly_with_idle_clients() {
        let profile = TempDirGuard::new("conn_limit");
        let (client, inbox) = QueuedDocumentHost::pair(16);
        let (running, pump_handle) = spawn_session_pump(inbox);

        let cfg = ControlServerConfig {
            bind_host: "localhost".to_owned(),
            bind_port: 0,
            profile_dir: profile.path().to_path_buf(),
            instance_id: "conn-cap".to_owned(),
            auth_timeout: Duration::from_secs(30),
            max_line_bytes: 4096,
            max_connections: 2,
        };
        let mut server = ControlServer::start_with_client(cfg, client).expect("start server");
        let addr = server.local_addr();
        let key_path = server.key_path().to_path_buf();

        let mut c1 =
            ControlClient::connect_from_profile(addr, profile.path(), "conn-cap").expect("c1");
        let c2 = ControlClient::connect_from_profile(addr, profile.path(), "conn-cap").expect("c2");

        // Verify c1 and c2 hold both slots, so c3 is rejected cleanly.
        assert_eq!(c1.snapshot().unwrap().word_count, 0);
        let mut c3 = ControlClient::connect_unauthenticated(addr).expect("c3 tcp connect");
        let sat_resp = c3.raw_line(r#"{"op":"snapshot"}"#);
        assert!(
            sat_resp.is_err()
                || sat_resp.is_ok_and(|r| !r.ok && r.code == Some(ControlErrorCode::Rejected))
        );
        drop(c3);

        // Dropping c2 frees a slot via RAII ConnectionSlotGuard so a fresh connection succeeds.
        drop(c2);
        let mut c4 = None;
        for _ in 0..25 {
            if let Ok(cli) = ControlClient::connect_from_profile(addr, profile.path(), "conn-cap") {
                c4 = Some(cli);
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let mut c4 = c4.expect("slot released after c2 drop");
        assert_eq!(c4.snapshot().unwrap().word_count, 0);

        // stop() joins even with long-auth-timeout idle authenticated clients in < 250ms.
        let stop_start = Instant::now();
        server.stop();
        assert!(
            stop_start.elapsed() < Duration::from_millis(250),
            "stop() took too long: {:?}",
            stop_start.elapsed()
        );
        assert!(!key_path.exists());
        drop(c1);
        drop(c4);

        running.store(false, Ordering::Release);
        pump_handle.join().unwrap();
    }

    #[test]
    fn concurrent_connections_and_atomic_replay_rejection_work_cleanly() {
        let profile = TempDirGuard::new("concurrent_replay");
        let (client, inbox) = QueuedDocumentHost::pair(32);
        let (running, pump_handle) = spawn_session_pump(inbox);

        let cfg = ControlServerConfig {
            bind_host: "127.0.0.1".to_owned(),
            bind_port: 0,
            profile_dir: profile.path().to_path_buf(),
            instance_id: "conc".to_owned(),
            auth_timeout: Duration::from_secs(5),
            max_line_bytes: ResourceLimits::DEFAULT.max_control_line_bytes,
            max_connections: 6,
        };
        let mut server = ControlServer::start_with_client(cfg, client).expect("start server");
        let addr = server.local_addr();

        let barrier = Arc::new(std::sync::Barrier::new(4));
        let mut handles = Vec::new();
        for _ in 0..4 {
            let p_dir = profile.path().to_path_buf();
            let b = Arc::clone(&barrier);
            handles.push(std::thread::spawn(move || {
                let mut cli = ControlClient::connect_from_profile(addr, &p_dir, "conc").unwrap();
                b.wait();
                cli.execute(
                    CommandRequest::new(
                        CommandId::new("edit.insertText").unwrap(),
                        json!({ "text": "OnlyOnce " }),
                    )
                    .with_request_id("shared-race-id"),
                )
            }));
        }

        let mut ok_count = 0usize;
        let mut rejected_count = 0usize;
        for h in handles {
            match h.join().unwrap() {
                Ok(_) => ok_count += 1,
                Err(err) => {
                    assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
                    rejected_count += 1;
                }
            }
        }
        assert_eq!(ok_count, 1);
        assert_eq!(rejected_count, 3);

        let mut reader = ControlClient::connect_from_profile(addr, profile.path(), "conc").unwrap();
        let wc = reader
            .execute(CommandRequest::new(
                CommandId::new("doc.wordCount").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert_eq!(wc.data["words"], 1);

        // Spare slot holds an idle unauthenticated client; stop() still completes in < 250ms.
        let unauth_idle =
            ControlClient::connect_unauthenticated(addr).expect("idle unauthenticated client");
        let stop_start = Instant::now();
        server.stop();
        assert!(
            stop_start.elapsed() < Duration::from_millis(250),
            "stop() with idle unauth client took too long: {:?}",
            stop_start.elapsed()
        );
        drop(unauth_idle);
        drop(reader);
        running.store(false, Ordering::Release);
        pump_handle.join().unwrap();
    }

    #[test]
    fn seen_request_ids_evicts_oldest_at_max_cap() {
        let mut seen = SeenRequestIds::new(MAX_SEEN_REQUEST_IDS);
        for i in 0..MAX_SEEN_REQUEST_IDS {
            assert!(seen.check_and_insert(format!("id-{i}")));
        }
        assert!(!seen.check_and_insert("id-0".to_owned()));
        assert!(seen.check_and_insert("id-new".to_owned()));
        // id-0 was evicted when id-new entered at capacity.
        assert!(seen.check_and_insert("id-0".to_owned()));
    }

    #[test]
    fn control_server_blocks_trickle_slowloris_pipelined_oversize_and_invalid_prequeue_params() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpStream;

        let profile = TempDirGuard::new("edge_framing");
        let (client, inbox) = QueuedDocumentHost::pair(16);
        let (running, pump_handle) = spawn_session_pump(inbox);

        let cfg = ControlServerConfig {
            bind_host: "127.0.0.1".to_owned(),
            bind_port: 0,
            profile_dir: profile.path().to_path_buf(),
            instance_id: "edge".to_owned(),
            auth_timeout: Duration::from_millis(120),
            max_line_bytes: 512,
            max_connections: 6,
        };
        let mut server = ControlServer::start_with_client(cfg, client).expect("start server");
        let addr = server.local_addr();

        // 1) Trickle/slowloris 1-byte sends still hit the cumulative auth_timeout deadline.
        let mut trickle = TcpStream::connect(addr).expect("connect trickle");
        trickle
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        for chunk in [b"{".as_slice(), b"\"op\":", b"\"auth\""] {
            trickle.write_all(chunk).unwrap();
            trickle.flush().unwrap();
            std::thread::sleep(Duration::from_millis(45));
        }
        let mut trickle_out = Vec::new();
        let _ = trickle.read_to_end(&mut trickle_out);
        let trickle_str = String::from_utf8_lossy(&trickle_out);
        assert!(
            trickle_str.contains("Unauthorized"),
            "trickle unauthenticated client must hit Unauthorized timeout, got `{trickle_str}`"
        );

        // 2) Pipelined second frame after an oversized line is never executed, and socket closes.
        let key_hex = rocx_control_key::read_control_key(profile.path(), "edge").unwrap();
        let mut raw_pipe = TcpStream::connect(addr).expect("connect pipe");
        raw_pipe
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let auth_frame = format!(r#"{{"op":"auth","key":"{key_hex}"}}"#);
        raw_pipe.write_all(auth_frame.as_bytes()).unwrap();
        raw_pipe.write_all(b"\n").unwrap();
        raw_pipe.flush().unwrap();
        let mut auth_buf = [0u8; 256];
        let n = raw_pipe.read(&mut auth_buf).unwrap();
        assert!(String::from_utf8_lossy(&auth_buf[..n]).contains(r#""ok":true"#));

        let mut pipelined = "x".repeat(600);
        pipelined.push('\n');
        pipelined
            .push_str(r#"{"op":"execute","command":"edit.insertText","params":{"text":"PWNED"}}"#);
        pipelined.push('\n');
        raw_pipe.write_all(pipelined.as_bytes()).unwrap();
        raw_pipe.flush().unwrap();
        let mut pipe_resp = Vec::new();
        let _ = raw_pipe.read_to_end(&mut pipe_resp);
        let pipe_str = String::from_utf8_lossy(&pipe_resp);
        assert!(
            pipe_str.contains("PayloadTooLarge"),
            "expected PayloadTooLarge, got `{pipe_str}`"
        );
        assert!(!pipe_str.contains("PWNED"));

        // 3) ControlClient closes itself cleanly after PayloadTooLarge / server response overflow.
        let mut verify_client =
            ControlClient::connect_from_profile(addr, profile.path(), "edge").unwrap();
        assert_eq!(verify_client.snapshot().unwrap().word_count, 0);

        let big_req = "y".repeat(600);
        let big_resp = verify_client.raw_line(&big_req).unwrap();
        assert_eq!(big_resp.code, Some(ControlErrorCode::PayloadTooLarge));
        assert!(
            verify_client.snapshot().is_err(),
            "client must refuse reuse after PayloadTooLarge closed the connection"
        );

        // 4) Malformed params (non-object or depth > 32) reject before recording request_id,
        // and read-only `doc.find` allows repeated request_id cleanly.
        let mut cli = ControlClient::connect_from_profile(addr, profile.path(), "edge").unwrap();
        let bad_shape = cli
            .raw_line(r#"{"op":"execute","command":"edit.insertText","params":[1,2,3],"request_id":"reuse-after-bad"}"#)
            .unwrap();
        assert_eq!(bad_shape.code, Some(ControlErrorCode::BadRequest));

        let mut deep = json!(1);
        for _ in 0..=crate::limits::MAX_COMMAND_PARAMS_DEPTH {
            deep = json!({ "n": deep });
        }
        let deep_err = cli
            .execute(
                CommandRequest::new(CommandId::new("edit.insertText").unwrap(), deep)
                    .with_request_id("reuse-after-bad"),
            )
            .expect_err("deep params must fail pre-queue");
        assert_eq!(deep_err.control_error_code(), ControlErrorCode::BadRequest);

        let ok_after_bad = cli
            .execute(
                CommandRequest::new(
                    CommandId::new("edit.insertText").unwrap(),
                    json!({ "text": "Alpha" }),
                )
                .with_request_id("reuse-after-bad"),
            )
            .expect("request_id must still be unused after pre-queue BadRequest");
        assert_eq!(ok_after_bad.snapshot.word_count, 1);

        let find_req = CommandRequest::new(
            CommandId::new("doc.find").unwrap(),
            json!({ "query": "Alpha", "selectMatch": false }),
        )
        .with_request_id("find-idempotent-1");
        assert_eq!(
            cli.execute(find_req.clone()).unwrap().data["totalMatches"],
            1
        );
        assert_eq!(cli.execute(find_req).unwrap().data["totalMatches"], 1);

        drop(cli);
        server.stop();
        running.store(false, Ordering::Release);
        pump_handle.join().unwrap();
    }

    #[test]
    fn control_server_routes_phase2_review_compare_and_version_commands_with_sandbox_and_idempotency()
     {
        use rocx_contracts::AuthorIdentity;
        use rocx_store::OoxmlPackage;
        use rocx_versioning::{VersionStore, VersionStoreConfig};

        let root = TempDirGuard::new("phase2_ctrl");
        let profile = root.path().join("profile");
        let read_dir = root.path().join("read");
        let write_dir = root.path().join("write");
        let outside_dir = root.path().join("outside");
        let versions_root = root.path().join("versions");
        std::fs::create_dir_all(&profile).unwrap();
        std::fs::create_dir_all(&read_dir).unwrap();
        std::fs::create_dir_all(&write_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let orig_path = read_dir.join("orig.docx");
        let rev_path = read_dir.join("rev.docx");
        let outside_path = outside_dir.join("outside.docx");
        let blank_bytes = OoxmlPackage::new_blank().to_bytes().unwrap();
        std::fs::write(&orig_path, &blank_bytes).unwrap();
        std::fs::write(&rev_path, &blank_bytes).unwrap();
        std::fs::write(&outside_path, &blank_bytes).unwrap();

        let vstore = Arc::new(
            VersionStore::new(VersionStoreConfig::with_versions_root(&versions_root)).unwrap(),
        );
        let sandbox =
            crate::sandbox::PathSandbox::confined(vec![read_dir], vec![write_dir.clone()]);
        let (client, mut inbox) = QueuedDocumentHost::pair(32);
        let running = Arc::new(AtomicBool::new(true));
        let running_pump = Arc::clone(&running);
        let pump_handle = std::thread::spawn(move || {
            let mut session = EditorSession::new_blank(SessionConfig {
                sandbox,
                version_store: Some(vstore),
                author: AuthorIdentity::new("Alice", Some("A")).unwrap(),
                date_override: Some("2026-11-22T12:00:00Z".to_owned()),
                ..SessionConfig::default()
            })
            .unwrap();
            while running_pump.load(Ordering::Acquire) {
                if inbox.drain_on_main_thread(&mut session) == 0 {
                    thread_sleep_short();
                }
            }
        });

        let cfg = ControlServerConfig {
            bind_host: "127.0.0.1".to_owned(),
            bind_port: 0,
            profile_dir: profile.clone(),
            instance_id: "phase2".to_owned(),
            auth_timeout: Duration::from_secs(5),
            max_line_bytes: ResourceLimits::DEFAULT.max_control_line_bytes,
            max_connections: 4,
        };
        let mut server = ControlServer::start_with_client(cfg, client).expect("start server");
        let mut cli =
            ControlClient::connect_from_profile(server.local_addr(), &profile, "phase2").unwrap();

        // Read-only Phase 2 & Phase 4 query commands are idempotent across identical request_id.
        for ro_cmd in [
            "review.listChanges",
            "comment.listThreads",
            "version.list",
            "headerFooter.state",
            "print.listPrinters",
            "print.planJob",
            "privacy.auditMetadata",
            "redact.listMarks",
        ] {
            let req = CommandRequest::new(CommandId::new(ro_cmd).unwrap(), json!({}))
                .with_request_id(format!("ro-{ro_cmd}"));
            cli.execute(req.clone()).expect("first read-only query");
            cli.execute(req).expect("replayed read-only query allowed");
        }
        let loss_req = CommandRequest::new(
            CommandId::new("file.inspectExportLoss").unwrap(),
            json!({ "format": "rtf" }),
        )
        .with_request_id("ro-file.inspectExportLoss");
        cli.execute(loss_req.clone())
            .expect("first export loss inspection");
        cli.execute(loss_req)
            .expect("replayed export loss inspection allowed");

        // Mutating comment.create rejects duplicate request_id without double-creating.
        let comment_req = CommandRequest::new(
            CommandId::new("comment.create").unwrap(),
            json!({ "text": "Control comment" }),
        )
        .with_request_id("mut-comment-1");
        let created = cli
            .execute(comment_req.clone())
            .expect("first comment.create");
        assert!(created.changed);
        let dup_comment = cli
            .execute(comment_req)
            .expect_err("duplicate comment.create request_id must fail");
        assert_eq!(dup_comment.control_error_code(), ControlErrorCode::Rejected);
        let threads = cli
            .execute(CommandRequest::new(
                CommandId::new("comment.listThreads").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert_eq!(threads.data["threads"].as_array().unwrap().len(), 1);

        // compare.documents enforces PathSandbox and replay protection.
        let esc = cli
            .execute(
                CommandRequest::new(
                    CommandId::new("compare.documents").unwrap(),
                    json!({
                        "originalPath": outside_path.to_string_lossy(),
                        "revisedPath": rev_path.to_string_lossy(),
                    }),
                )
                .with_request_id("cmp-esc-1"),
            )
            .expect_err("sandbox escape via control must fail");
        assert_eq!(esc.control_error_code(), ControlErrorCode::Rejected);

        let cmp_req = CommandRequest::new(
            CommandId::new("compare.documents").unwrap(),
            json!({
                "originalPath": orig_path.to_string_lossy(),
                "revisedPath": rev_path.to_string_lossy(),
                "outputPath": write_dir.join("out.docx").to_string_lossy(),
            }),
        )
        .with_request_id("cmp-ok-1");
        cli.execute(cmp_req.clone()).expect("first compare");
        let dup_cmp = cli
            .execute(cmp_req)
            .expect_err("duplicate compare request_id must fail");
        assert_eq!(dup_cmp.control_error_code(), ControlErrorCode::Rejected);

        // version.saveNamed + replay rejection.
        let ver_req = CommandRequest::new(
            CommandId::new("version.saveNamed").unwrap(),
            json!({ "label": "Control V1" }),
        )
        .with_request_id("ver-save-1");
        cli.execute(ver_req.clone()).expect("saveNamed");
        let dup_ver = cli
            .execute(ver_req)
            .expect_err("duplicate version.saveNamed request_id must fail");
        assert_eq!(dup_ver.control_error_code(), ControlErrorCode::Rejected);
        let vlist = cli
            .execute(CommandRequest::new(
                CommandId::new("version.list").unwrap(),
                json!({}),
            ))
            .unwrap();
        assert_eq!(vlist.data["versions"].as_array().unwrap().len(), 1);

        drop(cli);
        server.stop();
        running.store(false, Ordering::Release);
        pump_handle.join().unwrap();
    }
}
