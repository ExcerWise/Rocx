//! Unified Phase 1 `CommandId` registry, JSON parameter validation, and panic-safe dispatch.

pub mod clipboard_search;
pub mod editing;
pub mod formatting;
pub mod io_ops;
pub mod mail_merge;
pub mod master_convert;
pub mod outline;
pub mod proofing;
pub mod query;
pub mod review;
pub mod structure;
pub mod styles;
pub mod versioning;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use rocx_contracts::{CommandId, NodeId, PartId, RevisionId};
use rocx_i18n::catalog;
use rocx_store::{
    DocumentProtectionEdit, NodeKind, OoxmlElement, OoxmlPackage, OoxmlPart, PartIndex,
    StoreRejection, StoryScope, is_paragraph_forms_protected, read_document_protection,
    read_tracking_settings, resolve_internal_target,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::error::CommandError;
use crate::limits::MAX_COMMAND_PARAMS_DEPTH;
use crate::session::{EditorSession, SessionSnapshot};

pub(crate) type CanExecFn = fn(&EditorSession) -> CanExecuteState;
pub(crate) type ExecFn = fn(&mut EditorSession, &Value) -> Result<(bool, Value), CommandError>;

#[derive(Clone, Copy)]
pub(crate) struct RegisteredCommand {
    pub(crate) meta: CommandMeta,
    pub(crate) can_execute: CanExecFn,
    pub(crate) execute: ExecFn,
}

impl std::fmt::Debug for RegisteredCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RegisteredCommand")
            .field("meta", &self.meta)
            .finish_non_exhaustive()
    }
}

/// Unified command invocation envelope shared by UI chrome, shortcuts, CLI, and control bridge.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandRequest {
    /// Target canonical command identifier (for example `text.bold` or `edit.insertText`).
    pub command: CommandId,
    /// Optional JSON parameters object or scalar (`null` by default).
    #[serde(default)]
    pub params: serde_json::Value,
    /// Optional idempotency identifier used by the loopback control protocol for non-replayed mutations.
    #[serde(default)]
    pub request_id: Option<String>,
}

impl CommandRequest {
    /// Constructs a [`CommandRequest`] without a `request_id`.
    #[must_use]
    pub const fn new(command: CommandId, params: serde_json::Value) -> Self {
        Self {
            command,
            params,
            request_id: None,
        }
    }

    /// Attaches a control-protocol `request_id` to this request.
    #[must_use]
    pub fn with_request_id(mut self, request_id: impl Into<String>) -> Self {
        self.request_id = Some(request_id.into());
        self
    }
}

/// Live command availability, active toggle state, and localized disabled reason.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CanExecuteState {
    /// `true` when the command may execute against the current session state.
    pub enabled: bool,
    /// `true` when a toggle/choice command reflects an active state at the selection.
    pub active: bool,
    /// Localization key in `rocx-i18n` explaining why `enabled` is `false`, if any.
    pub reason_key: Option<&'static str>,
    /// Localized human-readable disabled reason (empty string when `enabled == true`).
    pub reason: String,
}

/// Result returned by [`EditorSession::execute_command`] and [`CommandRegistry::execute`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CommandOutcome {
    /// Executed command identifier.
    pub command: CommandId,
    /// Package revision after execution.
    pub revision: RevisionId,
    /// `true` when the command committed a state change.
    pub changed: bool,
    /// Command-specific structured JSON payload.
    pub data: serde_json::Value,
    /// Fresh UI snapshot reflecting post-command state.
    pub snapshot: SessionSnapshot,
}

/// Static metadata describing a registered command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct CommandMeta {
    /// Canonical dot-delimited command identifier.
    pub id: &'static str,
    /// `true` when executing the command may mutate the canonical OOXML package.
    pub mutates_document: bool,
    /// `true` when Phase 1 Call 1 blocks execution on `<w:trackRevisions/>` documents.
    pub blocks_under_track_revisions: bool,
}

/// Central deterministic registry mapping Phase 1 [`CommandId`]s to `can_execute` and execution handlers.
#[derive(Debug, Default)]
pub struct CommandRegistry {
    entries: BTreeMap<&'static str, RegisteredCommand>,
}

static BUILTIN_REGISTRY: LazyLock<CommandRegistry> =
    LazyLock::new(CommandRegistry::default_builtin);

/// Returns the process-wide static built-in [`CommandRegistry`].
#[must_use]
pub fn builtin_registry() -> &'static CommandRegistry {
    &BUILTIN_REGISTRY
}

impl CommandRegistry {
    /// Builds the Phase 1 built-in command registry with deterministic sorted iteration.
    #[must_use]
    pub fn default_builtin() -> Self {
        let mut entries = BTreeMap::new();
        editing::register(&mut entries);
        clipboard_search::register(&mut entries);
        formatting::register(&mut entries);
        structure::register(&mut entries);
        outline::register(&mut entries);
        styles::register(&mut entries);
        proofing::register(&mut entries);
        io_ops::register(&mut entries);
        mail_merge::register(&mut entries);
        query::register(&mut entries);
        review::register(&mut entries);
        versioning::register(&mut entries);
        Self { entries }
    }

    /// Returns static metadata for `id`, if registered.
    #[must_use]
    pub fn meta(&self, id: &str) -> Option<&CommandMeta> {
        self.entries.get(id).map(|e| &e.meta)
    }

    /// Returns `true` if `id` is registered.
    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        self.entries.contains_key(id)
    }

    /// Iterates registered command metadata in deterministic ASCII lexicographical order.
    pub fn iter_meta(&self) -> impl Iterator<Item = &CommandMeta> {
        self.entries.values().map(|e| &e.meta)
    }

    /// Evaluates command availability and active toggle state for `id` against `session`.
    #[must_use]
    pub fn can_execute(&self, session: &EditorSession, id: &CommandId) -> CanExecuteState {
        let Some(entry) = self.entries.get(id.as_str()) else {
            return localized_disabled(session, "disabledReason.notWired");
        };
        if is_protection_blocked_for_command(session, &entry.meta, None) {
            return localized_disabled(session, "disabledReason.viewing");
        }
        if entry.meta.blocks_under_track_revisions
            && is_tracked_changes_restricted(session.package())
        {
            return localized_disabled(session, "disabledReason.trackedOnly");
        }
        (entry.can_execute)(session)
    }

    /// Validates parameter depth and executes `req` against `session` inside an atomic panic-rollback boundary.
    pub fn execute(
        &self,
        session: &mut EditorSession,
        req: CommandRequest,
    ) -> Result<CommandOutcome, CommandError> {
        validate_json_depth(&req.params, MAX_COMMAND_PARAMS_DEPTH)?;
        let _ = obj_or_empty(&req.params)?;
        let Some(entry) = self.entries.get(req.command.as_str()).copied() else {
            return Err(CommandError::UnknownCommand(
                req.command.as_str().to_owned(),
            ));
        };
        if is_protection_blocked_for_command(session, &entry.meta, Some(&req.params)) {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }
        if entry.meta.blocks_under_track_revisions
            && !is_non_mutating_master_export(entry.meta.id, Some(&req.params))
            && is_tracked_changes_restricted(session.package())
        {
            return Err(CommandError::Rejected(
                StoreRejection::TrackedChangesUnsupported,
            ));
        }
        let params = req.params;
        let handler = entry.execute;
        rocx_recovery::record_crash_breadcrumb(
            req.command.as_str(),
            Some(session.lifecycle().opened_format.as_str()),
            Some(session.snapshot().revision.0),
        );
        session.run_protected_mutation(req.command, move |s| handler(s, &params))
    }
}

pub(crate) fn register_cmd(
    entries: &mut BTreeMap<&'static str, RegisteredCommand>,
    id: &'static str,
    mutates_document: bool,
    blocks_under_track_revisions: bool,
    can_execute: CanExecFn,
    execute: ExecFn,
) {
    entries.insert(
        id,
        RegisteredCommand {
            meta: CommandMeta {
                id,
                mutates_document,
                blocks_under_track_revisions,
            },
            can_execute,
            execute,
        },
    );
}

pub(crate) fn localized_reason(session: &EditorSession, key: &'static str) -> String {
    catalog(session.locale()).translate(key)
}

pub(crate) fn localized_disabled(session: &EditorSession, key: &'static str) -> CanExecuteState {
    CanExecuteState {
        enabled: false,
        active: false,
        reason_key: Some(key),
        reason: localized_reason(session, key),
    }
}

pub(crate) const fn enabled_state(active: bool) -> CanExecuteState {
    CanExecuteState {
        enabled: true,
        active,
        reason_key: None,
        reason: String::new(),
    }
}

fn is_tracked_changes_restricted(pkg: &OoxmlPackage) -> bool {
    let tracking = read_tracking_settings(pkg);
    tracking.track_revisions || tracking.restricted_to_tracked_changes
}

fn is_comment_mutation_id(id: &str) -> bool {
    matches!(
        id,
        "comment.create"
            | "comment.reply"
            | "comment.edit"
            | "comment.resolve"
            | "comment.reopen"
            | "comment.delete"
    )
}

fn is_comments_scope_replace(id: &str, params: Option<&Value>) -> bool {
    matches!(id, "doc.replace" | "doc.replaceAll")
        && params
            .and_then(Value::as_object)
            .and_then(|obj| obj.get("scope"))
            .and_then(Value::as_str)
            .is_some_and(|scope| scope.eq_ignore_ascii_case("comments"))
}

pub(crate) fn is_non_mutating_master_export(id: &str, params: Option<&Value>) -> bool {
    if id != "master.compileBook" {
        return false;
    }
    let Some(obj) = params.and_then(Value::as_object) else {
        return false;
    };
    let keys_ok = obj
        .keys()
        .all(|k| matches!(k.as_str(), "outputPath" | "insertChapterSectionBreaks"));
    let output_ok = obj
        .get("outputPath")
        .is_some_and(|v| matches!(v, Value::String(s) if !s.trim().is_empty()));
    let breaks_ok = obj
        .get("insertChapterSectionBreaks")
        .is_none_or(|v| matches!(v, Value::Null | Value::Bool(_)));
    keys_ok && output_ok && breaks_ok
}

fn is_protection_blocked_for_command(
    session: &EditorSession,
    meta: &CommandMeta,
    params: Option<&Value>,
) -> bool {
    if !meta.mutates_document
        || meta.id == "review.setDocumentProtection"
        || is_non_mutating_master_export(meta.id, params)
    {
        return false;
    }
    if session.is_viewing_mode() {
        return true;
    }
    if session.selection_touches_locked_subdoc()
        && !meta.id.starts_with("master.")
        && meta.id != "fields.updateAll"
    {
        return true;
    }
    let prot = read_document_protection(session.package());
    if !prot.enforced {
        return false;
    }
    match prot.edit {
        DocumentProtectionEdit::ReadOnly => true,
        DocumentProtectionEdit::Comments => {
            !is_comment_mutation_id(meta.id) && !is_comments_scope_replace(meta.id, params)
        }
        DocumentProtectionEdit::None
        | DocumentProtectionEdit::TrackedChanges
        | DocumentProtectionEdit::Forms => false,
    }
}

fn is_read_only_protected(pkg: &OoxmlPackage) -> bool {
    let prot = read_document_protection(pkg);
    prot.enforced
        && matches!(
            prot.edit,
            DocumentProtectionEdit::ReadOnly | DocumentProtectionEdit::Comments
        )
}

pub(crate) fn check_selection_editable(session: &EditorSession) -> Option<&'static str> {
    if session.is_viewing_mode()
        || is_read_only_protected(session.package())
        || session.selection_touches_locked_subdoc()
    {
        return Some("disabledReason.viewing");
    }
    let story = session.selection().story().clone();
    let ordered = session.ordered_selection();
    let Some((part_id, part)) = story_part_and_id(session.package(), &story) else {
        return Some("disabledReason.unavailable");
    };
    if selection_is_forms_protected(session, &story, &part_id, part, &ordered) {
        return Some("disabledReason.viewing");
    }
    if let Some(open_story) = session.store().open_story(&story) {
        let idx = open_story.index();
        if idx.content_controls().is_empty() {
            return None;
        }
        if is_node_content_locked_indexed(part, idx, ordered.start.paragraph_id)
            || (ordered.end.paragraph_id != ordered.start.paragraph_id
                && is_node_content_locked_indexed(part, idx, ordered.end.paragraph_id))
        {
            return Some("disabledReason.contentLocked");
        }
        return None;
    }
    if is_node_content_locked(&part.root, ordered.start.paragraph_id, false)
        || (ordered.end.paragraph_id != ordered.start.paragraph_id
            && is_node_content_locked(&part.root, ordered.end.paragraph_id, false))
    {
        return Some("disabledReason.contentLocked");
    }
    None
}

fn is_node_content_locked_indexed(part: &OoxmlPart, idx: &PartIndex, target: NodeId) -> bool {
    let mut cur = Some(target);
    let mut steps = 0usize;
    while let Some(id) = cur {
        steps += 1;
        if steps > 1024 {
            break;
        }
        if let Some(elem) = rocx_store::ops::find_element_indexed(part, idx, id)
            && elem.is_wml("sdt")
            && sdt_content_is_locked(elem)
        {
            return true;
        }
        cur = idx.parent_of(id);
    }
    false
}

fn selection_is_forms_protected(
    session: &EditorSession,
    story: &StoryScope,
    part_id: &PartId,
    part: &OoxmlPart,
    ordered: &crate::selection::OrderedSelection,
) -> bool {
    let prot = read_document_protection(session.package());
    if !prot.enforced || prot.edit != DocumentProtectionEdit::Forms {
        return false;
    }
    let check_pid = |idx: &PartIndex, pid: NodeId| {
        is_paragraph_forms_protected(session.package(), part_id, idx, pid)
    };
    let check_both = |idx: &PartIndex| {
        check_pid(idx, ordered.start.paragraph_id)
            || (ordered.end.paragraph_id != ordered.start.paragraph_id
                && check_pid(idx, ordered.end.paragraph_id))
    };
    if let Some(story_store) = session.store().open_story(story) {
        check_both(story_store.index())
    } else {
        let idx = PartIndex::build(part);
        check_both(&idx)
    }
}

pub(crate) fn ensure_selection_editable(session: &EditorSession) -> Result<(), CommandError> {
    let Some(reason_key) = check_selection_editable(session) else {
        return Ok(());
    };
    let rejection = match reason_key {
        "disabledReason.viewing" => StoreRejection::DocumentProtected,
        "disabledReason.contentLocked" => StoreRejection::ContentControlLocked,
        other => StoreRejection::InvalidOperation(other.to_owned()),
    };
    Err(CommandError::Rejected(rejection))
}

pub(crate) fn check_paragraphs_unprotected(
    session: &EditorSession,
    story: &StoryScope,
    part_id: &PartId,
    part_root: &OoxmlElement,
    pids: &[NodeId],
) -> Result<(), CommandError> {
    if pids.is_empty() {
        return Ok(());
    }
    let no_sdts = session
        .store()
        .open_story(story)
        .is_some_and(|s| s.index().content_controls().is_empty());
    if !no_sdts {
        if pids.len() == 1 {
            if is_node_content_locked(part_root, pids[0], false) {
                return Err(CommandError::Rejected(StoreRejection::ContentControlLocked));
            }
        } else {
            let targets: std::collections::HashSet<NodeId> = pids.iter().copied().collect();
            if any_node_content_locked(part_root, &targets, false) {
                return Err(CommandError::Rejected(StoreRejection::ContentControlLocked));
            }
        }
    }
    let prot = read_document_protection(session.package());
    if prot.enforced && prot.edit == DocumentProtectionEdit::Forms {
        let check_idx = |idx: &PartIndex| {
            pids.iter()
                .any(|&pid| is_paragraph_forms_protected(session.package(), part_id, idx, pid))
        };
        let blocked = if let Some(story_store) = session.store().open_story(story) {
            check_idx(story_store.index())
        } else if let Some(part) = story_part(session.package(), story) {
            check_idx(&PartIndex::build(part))
        } else {
            true
        };
        if blocked {
            return Err(CommandError::Rejected(StoreRejection::DocumentProtected));
        }
    }
    Ok(())
}

fn any_node_content_locked(
    elem: &OoxmlElement,
    targets: &std::collections::HashSet<NodeId>,
    parent_locked: bool,
) -> bool {
    let next_locked = parent_locked || (elem.is_wml("sdt") && sdt_content_is_locked(elem));
    if next_locked && targets.contains(&elem.id) {
        return true;
    }
    elem.children.iter().any(|c| {
        c.as_element()
            .is_some_and(|e| any_node_content_locked(e, targets, next_locked))
    })
}

pub(crate) fn is_node_content_locked(
    elem: &OoxmlElement,
    target: NodeId,
    parent_locked: bool,
) -> bool {
    fn find_locked(elem: &OoxmlElement, target: NodeId, parent_locked: bool) -> Option<bool> {
        let next_locked = parent_locked || (elem.is_wml("sdt") && sdt_content_is_locked(elem));
        if elem.id == target {
            return Some(next_locked);
        }
        elem.children
            .iter()
            .filter_map(rocx_store::OoxmlNode::as_element)
            .find_map(|e| find_locked(e, target, next_locked))
    }
    find_locked(elem, target, parent_locked).unwrap_or(false)
}

fn sdt_content_is_locked(sdt: &OoxmlElement) -> bool {
    sdt.children
        .iter()
        .find_map(|c| c.as_element().filter(|e| e.is_wml("sdtPr")))
        .and_then(|pr| {
            pr.children
                .iter()
                .find_map(|c| c.as_element().filter(|e| e.is_wml("lock")))
        })
        .and_then(|l| l.wml_attr("val"))
        .is_some_and(|v| matches!(v, "contentLocked" | "sdtContentLocked"))
}

pub(crate) fn story_part_and_id<'a>(
    pkg: &'a OoxmlPackage,
    scope: &StoryScope,
) -> Option<(rocx_contracts::PartId, &'a OoxmlPart)> {
    let pid = match scope {
        StoryScope::Body => pkg.main_part_id().clone(),
        StoryScope::HeaderFooter { rel_id } => {
            let rel = pkg
                .relationships()
                .find_by_id(Some(pkg.main_part_id()), rel_id)?;
            resolve_internal_target(Some(pkg.main_part_id()), &rel.raw_target).ok()?
        }
        StoryScope::NotesPart { note_kind } => {
            let name = match note_kind {
                rocx_store::NoteKind::Footnote => "word/footnotes.xml",
                rocx_store::NoteKind::Endnote => "word/endnotes.xml",
            };
            rocx_contracts::PartId::new(name).ok()?
        }
        StoryScope::Comments => rocx_contracts::PartId::new("word/comments.xml").ok()?,
    };
    pkg.part(&pid).map(|part| (pid, part))
}

pub(crate) fn story_part<'a>(pkg: &'a OoxmlPackage, scope: &StoryScope) -> Option<&'a OoxmlPart> {
    story_part_and_id(pkg, scope).map(|(_, part)| part)
}

pub(crate) fn collect_story_paragraphs(part: &OoxmlPart) -> Vec<NodeId> {
    let mut out = Vec::new();
    collect_paragraphs_in_elem(&part.root, &mut out);
    out
}

fn collect_paragraphs_in_elem(elem: &OoxmlElement, out: &mut Vec<NodeId>) {
    if elem.kind == NodeKind::Paragraph {
        out.push(elem.id);
        return;
    }
    for child in &elem.children {
        if let Some(ce) = child.as_element() {
            collect_paragraphs_in_elem(ce, out);
        }
    }
}

pub(crate) fn obj_or_empty(params: &Value) -> Result<&Map<String, Value>, CommandError> {
    static EMPTY: LazyLock<Map<String, Value>> = LazyLock::new(Map::new);
    match params {
        Value::Null => Ok(&EMPTY),
        Value::Object(map) => Ok(map),
        _ => Err(CommandError::BadRequest(
            "command params must be a JSON object or null".to_owned(),
        )),
    }
}

pub(crate) fn req_str<'a>(map: &'a Map<String, Value>, key: &str) -> Result<&'a str, CommandError> {
    map.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| CommandError::BadRequest(format!("missing required string `{key}`")))
}

pub(crate) fn opt_str<'a>(
    map: &'a Map<String, Value>,
    key: &str,
) -> Result<Option<&'a str>, CommandError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(CommandError::BadRequest(format!(
            "`{key}` must be a string or null"
        ))),
    }
}

pub(crate) fn opt_bool(map: &Map<String, Value>, key: &str) -> Result<Option<bool>, CommandError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(CommandError::BadRequest(format!(
            "`{key}` must be a boolean or null"
        ))),
    }
}

pub(crate) fn req_bool(map: &Map<String, Value>, key: &str) -> Result<bool, CommandError> {
    map.get(key)
        .and_then(Value::as_bool)
        .ok_or_else(|| CommandError::BadRequest(format!("missing required boolean `{key}`")))
}

pub(crate) fn reject_unknown_keys(
    map: &Map<String, Value>,
    allowed: &[&str],
) -> Result<(), CommandError> {
    for key in map.keys() {
        if !allowed.contains(&key.as_str()) {
            return Err(CommandError::BadRequest(format!(
                "unknown command parameter `{key}`"
            )));
        }
    }
    Ok(())
}

pub(crate) fn opt_u64(map: &Map<String, Value>, key: &str) -> Result<Option<u64>, CommandError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_u64()
            .ok_or_else(|| CommandError::BadRequest(format!("`{key}` must be an unsigned integer")))
            .map(Some),
    }
}

pub(crate) fn opt_u32(map: &Map<String, Value>, key: &str) -> Result<Option<u32>, CommandError> {
    match opt_u64(map, key)? {
        None => Ok(None),
        Some(n) => u32::try_from(n)
            .map(Some)
            .map_err(|_| CommandError::BadRequest(format!("`{key}` out of u32 range"))),
    }
}

pub(crate) fn opt_usize(
    map: &Map<String, Value>,
    key: &str,
) -> Result<Option<usize>, CommandError> {
    match opt_u64(map, key)? {
        None => Ok(None),
        Some(n) => usize::try_from(n)
            .map(Some)
            .map_err(|_| CommandError::BadRequest(format!("`{key}` exceeds usize"))),
    }
}

pub(crate) fn req_usize(map: &Map<String, Value>, key: &str) -> Result<usize, CommandError> {
    opt_usize(map, key)?
        .ok_or_else(|| CommandError::BadRequest(format!("missing required integer `{key}`")))
}

pub(crate) fn opt_i32(map: &Map<String, Value>, key: &str) -> Result<Option<i32>, CommandError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let n = v
                .as_i64()
                .ok_or_else(|| CommandError::BadRequest(format!("`{key}` must be an integer")))?;
            i32::try_from(n)
                .map(Some)
                .map_err(|_| CommandError::BadRequest(format!("`{key}` out of i32 range")))
        }
    }
}

pub(crate) fn req_i32(map: &Map<String, Value>, key: &str) -> Result<i32, CommandError> {
    opt_i32(map, key)?
        .ok_or_else(|| CommandError::BadRequest(format!("missing required integer `{key}`")))
}

pub(crate) fn opt_i64(map: &Map<String, Value>, key: &str) -> Result<Option<i64>, CommandError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_i64()
            .ok_or_else(|| CommandError::BadRequest(format!("`{key}` must be an integer")))
            .map(Some),
    }
}

pub(crate) fn req_i64(map: &Map<String, Value>, key: &str) -> Result<i64, CommandError> {
    opt_i64(map, key)?
        .ok_or_else(|| CommandError::BadRequest(format!("missing required integer `{key}`")))
}

pub(crate) fn opt_f64(map: &Map<String, Value>, key: &str) -> Result<Option<f64>, CommandError> {
    match map.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => v
            .as_f64()
            .ok_or_else(|| CommandError::BadRequest(format!("`{key}` must be a number")))
            .map(Some),
    }
}

pub(crate) fn req_f64(map: &Map<String, Value>, key: &str) -> Result<f64, CommandError> {
    opt_f64(map, key)?
        .ok_or_else(|| CommandError::BadRequest(format!("missing required number `{key}`")))
}

pub(crate) fn opt_node_id(
    map: &Map<String, Value>,
    key: &str,
) -> Result<Option<NodeId>, CommandError> {
    Ok(opt_u64(map, key)?.map(NodeId))
}

pub(crate) fn req_node_id(map: &Map<String, Value>, key: &str) -> Result<NodeId, CommandError> {
    opt_node_id(map, key)?
        .ok_or_else(|| CommandError::BadRequest(format!("missing required NodeId `{key}`")))
}

pub(crate) fn opt_node_id_list(
    map: &Map<String, Value>,
    key: &str,
) -> Result<Option<Vec<NodeId>>, CommandError> {
    let Some(raw) = map.get(key) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let arr = raw
        .as_array()
        .ok_or_else(|| CommandError::BadRequest(format!("`{key}` must be an integer array")))?;
    let mut out = Vec::with_capacity(arr.len());
    for v in arr {
        let id = v
            .as_u64()
            .ok_or_else(|| CommandError::BadRequest(format!("`{key}` items must be NodeIds")))?;
        out.push(NodeId(id));
    }
    Ok(Some(out))
}

pub(crate) fn parse_double_opt_str(
    map: &Map<String, Value>,
    key: &str,
) -> Result<Option<Option<String>>, CommandError> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Null) => Ok(Some(None)),
        Some(Value::String(s)) => Ok(Some(Some(s.clone()))),
        Some(_) => Err(CommandError::BadRequest(format!(
            "`{key}` must be string or null"
        ))),
    }
}

pub(crate) fn u32_to_usize(v: u32) -> usize {
    usize::try_from(v).unwrap_or(usize::MAX)
}

pub(crate) fn usize_to_u32(v: usize) -> Result<u32, CommandError> {
    u32::try_from(v).map_err(|_| CommandError::BadRequest("UTF-16 offset exceeds u32".to_owned()))
}

/// R7 sandbox-aware read path resolver (`PathSandbox::resolve_read_path` + leaf symlink guard).
pub(crate) fn resolve_read_str(
    session: &EditorSession,
    raw: &str,
) -> Result<PathBuf, CommandError> {
    let raw_path = Path::new(raw.trim());
    let resolved = session.sandbox().resolve_read_path(raw_path)?;
    crate::sandbox::ensure_safe_read_leaf(raw_path)?;
    Ok(resolved)
}

/// R7 sandbox-aware read directory resolver (`PathSandbox::resolve_read_dir`).
pub(crate) fn resolve_read_dir_str(
    session: &EditorSession,
    raw: &str,
) -> Result<PathBuf, CommandError> {
    session.sandbox().resolve_read_dir(Path::new(raw.trim()))
}

/// R7 sandbox-aware write path resolver (`PathSandbox::resolve_write_path`).
pub(crate) fn resolve_write_str(
    session: &EditorSession,
    raw: &str,
) -> Result<PathBuf, CommandError> {
    session.sandbox().resolve_write_path(Path::new(raw.trim()))
}

/// R7 bounded regular-file read capped at `max_bytes` via `sandbox::read_bounded_regular_file`.
pub(crate) fn read_bounded_file(path: &Path, max_bytes: usize) -> Result<Vec<u8>, CommandError> {
    crate::sandbox::read_bounded_regular_file(path, max_bytes)
}

/// Iteratively validates that `value`'s JSON array/object nesting depth does not exceed
/// `max_depth`.
///
/// # Errors
///
/// Returns [`CommandError::BadRequest`] when nested arrays or objects exceed `max_depth`.
pub fn validate_json_depth(value: &Value, max_depth: usize) -> Result<(), CommandError> {
    let mut stack = vec![(value, 0usize)];
    while let Some((cur, depth)) = stack.pop() {
        match cur {
            Value::Array(items) => {
                let d = depth + 1;
                if d > max_depth {
                    return Err(CommandError::BadRequest(format!(
                        "command params JSON nesting depth exceeds {max_depth}"
                    )));
                }
                for item in items {
                    stack.push((item, d));
                }
            }
            Value::Object(map) => {
                let d = depth + 1;
                if d > max_depth {
                    return Err(CommandError::BadRequest(format!(
                        "command params JSON nesting depth exceeds {max_depth}"
                    )));
                }
                for val in map.values() {
                    stack.push((val, d));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
