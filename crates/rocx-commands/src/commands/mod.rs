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
mod tests {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use rocx_contracts::{CommandId, ControlErrorCode, ResourceLimits};
    use rocx_io::{FormatId, FormatRegistry, ImportOptions};
    use rocx_layout::CaretPosition;
    use rocx_recovery::{DocumentId, RecoveryConfig, RecoveryStore, RecoveryWorker};
    use rocx_store::{
        OoxmlPackage, StoryScope, StyleDefinition, StyleKind, StyleOp, TransactionOptions,
        canonical_ooxml_hash, embedded_default_normal_dotx, get_style,
        project_final_paragraph_text,
    };
    use serde_json::{Value, json};

    use super::{CommandRegistry, CommandRequest};
    use crate::error::CommandError;
    use crate::limits::MAX_COMMAND_PARAMS_DEPTH;
    use crate::selection::DocumentSelection;
    use crate::session::{ChromeMode, EditorSession, SessionConfig};

    static TEMP_SEQ: AtomicU64 = AtomicU64::new(1);

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(prefix: &str) -> Self {
            let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "rust_docx_cmd_{prefix}_{}_{}",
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

    fn cmd(id: &str) -> CommandId {
        CommandId::new(id).expect("valid CommandId")
    }

    fn exec(
        session: &mut EditorSession,
        id: &str,
        params: Value,
    ) -> Result<super::CommandOutcome, CommandError> {
        session.execute_command(CommandRequest::new(cmd(id), params))
    }

    fn verify_editing_formatting_proofing(
        session: &mut EditorSession,
        part_id: &rocx_contracts::PartId,
        p0: rocx_contracts::NodeId,
    ) {
        let ins = exec(session, "edit.insertText", json!({ "text": "Helo world" })).unwrap();
        assert!(ins.changed);
        assert_eq!(ins.snapshot.word_count, 2);
        assert_eq!(ins.snapshot.selection.focus().utf16_offset, 10);

        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 4,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let before_bold = session.can_execute(&cmd("text.bold"));
        assert!(before_bold.enabled && !before_bold.active);

        let bold_out = exec(session, "text.bold", json!({})).unwrap();
        assert!(bold_out.changed);
        let after_bold = session.can_execute(&cmd("text.bold"));
        assert!(after_bold.enabled && after_bold.active);

        let align_out = exec(session, "paragraph.align", json!({ "align": "center" })).unwrap();
        assert!(align_out.changed);
        assert!(session.can_execute(&cmd("paragraph.align")).enabled);

        let proof_out = exec(session, "proof.checkDocument", json!({})).unwrap();
        let spans = proof_out.data["spans"]
            .as_array()
            .expect("proof spans array");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0]["utf16Start"], 0);
        assert_eq!(spans[0]["utf16End"], 4);

        let fix_out = exec(
            session,
            "proof.replaceMisspelling",
            json!({
                "paragraphId": p0.0,
                "start": 0,
                "end": 4,
                "replacement": "Hello"
            }),
        )
        .unwrap();
        assert!(fix_out.changed);
        let p0_elem =
            rocx_store::ops::find_element_in_part(session.package().main_part(), p0).unwrap();
        assert_eq!(project_final_paragraph_text(p0_elem), "Hello world");

        let proof_after_fix = exec(session, "proof.checkDocument", json!({})).unwrap();
        assert_eq!(proof_after_fix.data["spans"].as_array().unwrap().len(), 0);
    }

    #[test]
    fn editing_formatting_table_style_and_proofing_commands_execute_and_undo() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let part_id = session.package().main_part_id().clone();
        let p0 = session.store().body().index().paragraphs()[0];
        verify_editing_formatting_proofing(&mut session, &part_id, p0);

        let tbl_out = exec(
            &mut session,
            "table.insert",
            json!({ "rows": 2, "cols": 2, "insertAfter": true }),
        )
        .unwrap();
        assert!(tbl_out.changed);
        let table_id = tbl_out.data["tableId"].as_u64().expect("tableId");
        let cell_ids: Vec<u64> = tbl_out.data["cellIds"]
            .as_array()
            .expect("cellIds")
            .iter()
            .map(|v| v.as_u64().unwrap())
            .collect();
        assert_eq!(cell_ids.len(), 4);

        let merge_out = exec(
            &mut session,
            "table.mergeCells",
            json!({ "tableId": table_id, "cellIds": [cell_ids[0], cell_ids[1]] }),
        )
        .unwrap();
        assert!(merge_out.changed);

        let create_style = exec(
            &mut session,
            "style.create",
            json!({
                "styleId": "Callout",
                "name": "Callout",
                "kind": "paragraph",
                "basedOn": "Normal",
                "rPr": [{ "local_name": "b", "attributes": {} }]
            }),
        )
        .unwrap();
        assert!(create_style.changed && get_style(session.package(), "Callout").is_some());

        let modify_style = exec(
            &mut session,
            "style.modify",
            json!({
                "styleId": "Callout",
                "name": "Callout Updated",
                "rPr": [{ "local_name": "i", "attributes": {} }]
            }),
        )
        .unwrap();
        assert!(modify_style.changed);
        assert_eq!(
            get_style(session.package(), "Callout").unwrap().name,
            "Callout Updated"
        );

        let rev_before_undo = session.snapshot().revision;
        assert!(session.can_execute(&cmd("edit.undo")).enabled);
        let undo_out = exec(&mut session, "edit.undo", json!({})).unwrap();
        assert!(undo_out.changed && undo_out.revision > rev_before_undo);
        assert_eq!(
            get_style(session.package(), "Callout").unwrap().name,
            "Callout"
        );
        assert!(session.can_execute(&cmd("edit.redo")).enabled);

        let redo_out = exec(&mut session, "edit.redo", json!({})).unwrap();
        assert!(redo_out.changed);
        assert_eq!(
            get_style(session.package(), "Callout").unwrap().name,
            "Callout Updated"
        );
    }

    #[test]
    fn tracked_changes_document_refuses_mutations_with_localized_reason() {
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{}"><w:body><w:p><w:r><w:t>Tracked</w:t></w:r></w:p></w:body></w:document>"#,
            rocx_store::WML_NS
        );
        let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
        let settings = format!(
            r#"<w:settings xmlns:w="{}"><w:trackRevisions/></w:settings>"#,
            rocx_store::WML_NS
        );
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        let mut session = EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap();
        let hash_before = canonical_ooxml_hash(
            session
                .package()
                .part(session.package().main_part_id())
                .unwrap(),
        );

        let registry = CommandRegistry::default_builtin();
        let mutating_ids: Vec<&'static str> = registry
            .iter_meta()
            .filter(|m| m.mutates_document)
            .map(|m| m.id)
            .collect();
        assert!(!mutating_ids.is_empty());

        // Tracked authoring supports text editing, formatting, clipboard, and find/replace.
        for tracked_ok in [
            "edit.insertText",
            "text.bold",
            "paragraph.align",
            "edit.paste",
            "doc.replace",
            "doc.replaceAll",
        ] {
            let state = session.can_execute(&cmd(tracked_ok));
            assert!(
                state.enabled,
                "expected {tracked_ok} enabled for tracked authoring"
            );
        }
        // Selecting non-empty text enables edit.cut under trackRevisions.
        exec(&mut session, "edit.selectAll", json!({})).unwrap();
        assert!(
            session.can_execute(&cmd("edit.cut")).enabled,
            "expected edit.cut enabled for non-collapsed selection under trackRevisions"
        );

        // Structural / non-tracked ops remain disabled under trackRevisions.
        for id_str in [
            "edit.insertPageBreak",
            "section.margins",
            "table.insert",
            "style.create",
            "proof.replaceMisspelling",
            "proof.setRunLanguage",
        ] {
            let state = session.can_execute(&cmd(id_str));
            assert!(
                !state.enabled,
                "expected {id_str} disabled under trackRevisions"
            );
            assert_eq!(state.reason_key, Some("disabledReason.trackedOnly"));
            assert!(!state.reason.is_empty());

            let err = exec(&mut session, id_str, json!({})).expect_err("must reject mutation");
            assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
        }

        // Locale change updates disabled reason localization cleanly.
        exec(&mut session, "view.set_locale", json!({ "locale": "de" })).unwrap();
        let de_state = session.can_execute(&cmd("table.insert"));
        assert_eq!(de_state.reason_key, Some("disabledReason.trackedOnly"));
        assert_ne!(
            de_state.reason,
            "This document permits edits only as tracked changes"
        );

        // Non-mutating commands remain enabled.
        assert!(session.can_execute(&cmd("proof.checkDocument")).enabled);
        assert!(session.can_execute(&cmd("view.zoom_in")).enabled);
        assert_eq!(
            canonical_ooxml_hash(
                session
                    .package()
                    .part(session.package().main_part_id())
                    .unwrap()
            ),
            hash_before
        );
    }

    #[test]
    fn lossy_import_blocks_overwrite_save_and_requires_save_as() {
        let dir = TempDirGuard::new("lossy_save");
        let rec_dir = TempDirGuard::new("lossy_rec");
        let rec_store = RecoveryStore::new(rec_dir.path(), RecoveryConfig::default()).unwrap();
        let worker = RecoveryWorker::spawn(rec_store).unwrap();
        let handle = worker.handle();

        let mut seed_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        exec(
            &mut seed_session,
            "edit.insertText",
            json!({ "text": "Lossy source content" }),
        )
        .unwrap();
        let pdf_path = dir.path().join("notes.pdf");
        exec(
            &mut seed_session,
            "file.export",
            json!({ "path": pdf_path.to_string_lossy(), "format": "pdf" }),
        )
        .unwrap();
        let original_pdf = std::fs::read(&pdf_path).unwrap();

        let mut session = EditorSession::new_blank(SessionConfig {
            document_id: Some(DocumentId::new("lossy-doc").unwrap()),
            recovery: Some(handle.clone()),
            ..SessionConfig::default()
        })
        .unwrap();

        let open_out = exec(
            &mut session,
            "file.open",
            json!({ "path": pdf_path.to_string_lossy() }),
        )
        .unwrap();
        assert!(open_out.snapshot.lossy_source);
        assert!(open_out.snapshot.requires_save_as);
        assert_eq!(open_out.snapshot.source_path, None);

        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Edited " }),
        )
        .unwrap();
        assert!(session.snapshot().dirty);

        // file.save must fail cleanly instructing Save As (.docx) without overwriting notes.pdf.
        let save_err = exec(&mut session, "file.save", json!({})).expect_err("save must fail");
        assert_eq!(save_err.control_error_code(), ControlErrorCode::Rejected);
        assert!(save_err.to_string().contains("Save As"));
        assert_eq!(std::fs::read(&pdf_path).unwrap(), original_pdf);

        // file.export writes .md and .pdf without binding source_path or clearing requires_save_as.
        let exported_md = dir.path().join("out.md");
        exec(
            &mut session,
            "file.export",
            json!({ "path": exported_md.to_string_lossy(), "format": "md" }),
        )
        .unwrap();
        assert!(exported_md.exists());
        assert!(session.requires_save_as());

        let exported_pdf = dir.path().join("out.pdf");
        exec(
            &mut session,
            "file.export",
            json!({ "path": exported_pdf.to_string_lossy(), "format": "pdf" }),
        )
        .unwrap();
        assert!(std::fs::read(&exported_pdf).unwrap().starts_with(b"%PDF-"));

        // file.saveAs binds .docx, clears dirty & lossy_source, and calls mark_saved_and_clear.
        let docx_path = dir.path().join("saved.docx");
        let save_as_out = exec(
            &mut session,
            "file.saveAs",
            json!({ "path": docx_path.to_string_lossy() }),
        )
        .unwrap();
        assert!(!save_as_out.snapshot.requires_save_as);
        assert!(!save_as_out.snapshot.lossy_source);
        assert!(!save_as_out.snapshot.dirty);
        assert_eq!(save_as_out.snapshot.source_path, Some(docx_path.clone()));
        assert!(docx_path.exists());

        // Subsequent edit + file.save succeeds directly to saved.docx.
        exec(&mut session, "edit.insertText", json!({ "text": "More " })).unwrap();
        let save_out = exec(&mut session, "file.save", json!({})).unwrap();
        assert!(!save_out.snapshot.dirty);

        drop(session);
        worker.shutdown();
    }

    #[test]
    fn native_markdown_open_edit_save_strips_unsupported_formatting_and_syncs_session() {
        let dir = TempDirGuard::new("native_md_save");
        let md_path = dir.path().join("notes.md");
        std::fs::write(&md_path, b"# Title\n\nBody text.").unwrap();

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let open_out = exec(
            &mut session,
            "file.open",
            json!({ "path": md_path.to_string_lossy() }),
        )
        .unwrap();
        assert!(!open_out.snapshot.lossy_source);
        assert!(!open_out.snapshot.requires_save_as);
        assert_eq!(open_out.snapshot.source_path, Some(md_path.clone()));
        assert_eq!(session.lifecycle().opened_format, FormatId::Markdown);
        assert!(
            !session
                .inspect_markdown_save_loss()
                .has_unsupported_formatting()
        );

        // Clean Markdown edit saves directly without re-importing or stripping.
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Edited " }),
        )
        .unwrap();
        let clean_save = exec(&mut session, "file.save", json!({})).unwrap();
        assert!(!clean_save.snapshot.dirty);
        assert_eq!(clean_save.data["syncedFromMarkdown"], false);
        assert_eq!(clean_save.data["strippedCategories"], json!([]));
        let disk_clean = std::fs::read_to_string(&md_path).unwrap();
        assert!(disk_clean.contains("Edited Title"), "{disk_clean}");

        // Applying unsupported formatting marks Markdown save lossy.
        exec(&mut session, "edit.selectAll", json!({})).unwrap();
        exec(&mut session, "text.color", json!({ "color": "#FF0000" })).unwrap();
        exec(&mut session, "text.underline", json!({ "value": "single" })).unwrap();
        exec(
            &mut session,
            "paragraph.align",
            json!({ "align": "center" }),
        )
        .unwrap();
        let pre_loss = session.inspect_markdown_save_loss();
        assert!(pre_loss.has_unsupported_formatting());
        assert!(
            pre_loss
                .categories
                .contains(&crate::MarkdownLossCategory::ColorsAndHighlighting)
        );
        assert!(
            pre_loss
                .categories
                .contains(&crate::MarkdownLossCategory::CharacterFormatting)
        );
        assert!(
            pre_loss
                .categories
                .contains(&crate::MarkdownLossCategory::ParagraphFormatting)
        );

        // Saving strips unsupported formatting on disk and syncs session so subsequent saves are clean.
        let lossy_save = exec(&mut session, "file.save", json!({})).unwrap();
        assert!(!lossy_save.snapshot.dirty);
        assert_eq!(lossy_save.data["syncedFromMarkdown"], true);
        assert!(
            !lossy_save.data["strippedCategories"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(lossy_save.snapshot.source_path, Some(md_path.clone()));
        assert!(
            !session
                .inspect_markdown_save_loss()
                .has_unsupported_formatting()
        );
        let disk_stripped = std::fs::read_to_string(&md_path).unwrap();
        assert!(disk_stripped.contains("Edited Title"), "{disk_stripped}");

        verify_save_as_markdown_from_styled_docx(dir.path());
    }

    fn verify_save_as_markdown_from_styled_docx(dir: &Path) {
        let mut docx_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        exec(
            &mut docx_session,
            "edit.insertText",
            json!({ "text": "Styled Docx Text" }),
        )
        .unwrap();
        exec(&mut docx_session, "edit.selectAll", json!({})).unwrap();
        exec(
            &mut docx_session,
            "text.color",
            json!({ "color": "#0000FF" }),
        )
        .unwrap();
        let saved_md = dir.join("converted.md");
        let save_as_md = exec(
            &mut docx_session,
            "file.saveAs",
            json!({ "path": saved_md.to_string_lossy() }),
        )
        .unwrap();
        assert!(!save_as_md.snapshot.requires_save_as);
        assert!(!save_as_md.snapshot.dirty);
        assert_eq!(save_as_md.data["syncedFromMarkdown"], true);
        assert_eq!(save_as_md.snapshot.source_path, Some(saved_md.clone()));
        assert_eq!(docx_session.lifecycle().opened_format, FormatId::Markdown);
        assert!(
            !docx_session
                .inspect_markdown_save_loss()
                .has_unsupported_formatting()
        );
    }

    fn seed_clean_odt_file(odt_path: &Path) {
        let mut seed = EditorSession::new_blank(SessionConfig::default()).unwrap();
        exec(
            &mut seed,
            "edit.insertText",
            json!({ "text": "Title line" }),
        )
        .unwrap();
        exec(&mut seed, "edit.selectAll", json!({})).unwrap();
        exec(&mut seed, "text.bold", json!({ "value": true })).unwrap();
        let before_source = seed.lifecycle().source_path.clone();
        let before_fmt = seed.lifecycle().opened_format.clone();
        let exp = exec(
            &mut seed,
            "file.export",
            json!({ "path": odt_path.to_string_lossy(), "format": "odt" }),
        )
        .unwrap();
        assert!(exp.data["bytes"].as_u64().unwrap() > 0);
        assert_eq!(seed.lifecycle().source_path, before_source);
        assert_eq!(seed.lifecycle().opened_format, before_fmt);
        assert!(seed.snapshot().dirty);
    }

    fn assert_keep_standard_docx_from_odt(session: &mut EditorSession, docx_path: &Path) {
        let out = exec(
            session,
            "file.saveAs",
            json!({ "path": docx_path.to_string_lossy() }),
        )
        .unwrap();
        assert!(!out.snapshot.lossy_source);
        assert!(!out.snapshot.requires_save_as);
        assert!(!out.snapshot.dirty);
        assert_eq!(out.data["syncedFromOdt"], false);
        assert_eq!(out.data["syncedFromMarkdown"], false);
        assert_eq!(out.data["strippedCategories"], json!([]));
        assert_eq!(session.lifecycle().opened_format, FormatId::Docx);

        let bytes = std::fs::read(docx_path).unwrap();
        let zip = rocx_store::read_zip_bounded(&bytes, &ResourceLimits::DEFAULT).unwrap();
        assert!(zip.get("word/document.xml").is_some());
        for odf_entry in [
            "mimetype",
            "content.xml",
            "styles.xml",
            "meta.xml",
            "settings.xml",
            "META-INF/manifest.xml",
        ] {
            assert!(
                zip.get(odf_entry).is_none(),
                "Keep-Standard .docx must not contain ODF entry `{odf_entry}`"
            );
        }
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        rocx_store::validate_package_invariants(&pkg).unwrap();
    }

    fn verify_save_as_odt_from_lossy_docx(dir: &Path) {
        let mut docx_session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        exec(
            &mut docx_session,
            "edit.insertText",
            json!({ "text": "Equation doc " }),
        )
        .unwrap();
        exec(
            &mut docx_session,
            "insert.equation",
            json!({ "linearText": "a+b=c" }),
        )
        .unwrap();
        exec(
            &mut docx_session,
            "insert.contentControl",
            json!({ "kind": "plainText", "alias": "Tag", "inline": false }),
        )
        .unwrap();

        let pre_loss = docx_session.inspect_odt_save_loss();
        assert!(pre_loss.has_unsupported_formatting());
        assert!(
            pre_loss
                .categories
                .contains(&crate::OdtLossCategory::MathEquations)
        );
        assert!(
            pre_loss
                .categories
                .contains(&crate::OdtLossCategory::ContentControlsAndForms)
        );

        let converted_odt = dir.join("converted.odt");
        let save_as_odt = exec(
            &mut docx_session,
            "file.saveAs",
            json!({ "path": converted_odt.to_string_lossy() }),
        )
        .unwrap();
        assert!(!save_as_odt.snapshot.requires_save_as);
        assert!(!save_as_odt.snapshot.dirty);
        assert!(!save_as_odt.snapshot.lossy_source);
        assert_eq!(save_as_odt.data["syncedFromOdt"], true);
        assert_eq!(save_as_odt.data["syncedFromMarkdown"], false);
        let stripped = save_as_odt.data["strippedCategories"].as_array().unwrap();
        assert!(stripped.iter().any(|v| v == "mathEquations"));
        assert!(stripped.iter().any(|v| v == "contentControlsAndForms"));
        assert_eq!(
            save_as_odt.snapshot.source_path,
            Some(converted_odt.clone())
        );
        assert_eq!(docx_session.lifecycle().opened_format, FormatId::Odt);
        assert!(
            !docx_session
                .inspect_odt_save_loss()
                .has_unsupported_formatting()
        );
    }

    #[test]
    fn native_odt_open_edit_save_syncs_lossy_and_preserves_keep_standard_docx() {
        let dir = TempDirGuard::new("native_odt_save");
        let odt_path = dir.path().join("notes.odt");
        seed_clean_odt_file(&odt_path);

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let open_out = exec(
            &mut session,
            "file.open",
            json!({ "path": odt_path.to_string_lossy() }),
        )
        .unwrap();
        assert!(!open_out.snapshot.lossy_source);
        assert!(!open_out.snapshot.requires_save_as);
        assert_eq!(open_out.snapshot.source_path, Some(odt_path.clone()));
        assert_eq!(session.lifecycle().opened_format, FormatId::Odt);
        assert!(!session.inspect_odt_save_loss().has_unsupported_formatting());

        // Clean edit + direct file.save writes ODT without stripping or re-importing.
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Edited " }),
        )
        .unwrap();
        let clean_save = exec(&mut session, "file.save", json!({})).unwrap();
        assert!(!clean_save.snapshot.dirty);
        assert_eq!(clean_save.data["syncedFromOdt"], false);
        assert_eq!(clean_save.data["syncedFromMarkdown"], false);
        assert_eq!(clean_save.data["strippedCategories"], json!([]));

        let disk_clean = std::fs::read(&odt_path).unwrap();
        let clean_reimported = FormatRegistry::with_builtin_codecs()
            .import_bytes(&FormatId::Odt, &disk_clean, &ImportOptions::default())
            .unwrap();
        let clean_p0 = clean_reimported
            .package
            .main_part()
            .root
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .find(|e| e.is_wml("body"))
            .unwrap()
            .children
            .iter()
            .filter_map(|n| n.as_element())
            .find(|e| e.is_wml("p"))
            .unwrap();
        assert!(project_final_paragraph_text(clean_p0).contains("Edited Title line"));

        // Adding an unsupported equation marks ODT save lossy and triggers post-save re-import sync.
        exec(
            &mut session,
            "insert.equation",
            json!({ "linearText": "x^2+y^2=z^2" }),
        )
        .unwrap();
        assert!(
            session
                .inspect_odt_save_loss()
                .categories
                .contains(&crate::OdtLossCategory::MathEquations)
        );
        let lossy_save = exec(&mut session, "file.save", json!({})).unwrap();
        assert!(!lossy_save.snapshot.dirty);
        assert_eq!(lossy_save.data["syncedFromOdt"], true);
        assert_eq!(lossy_save.data["syncedFromMarkdown"], false);
        assert_eq!(
            lossy_save.data["strippedCategories"],
            json!(["mathEquations"])
        );
        assert_eq!(lossy_save.snapshot.source_path, Some(odt_path.clone()));
        assert_eq!(session.lifecycle().opened_format, FormatId::Odt);
        assert!(!session.inspect_odt_save_loss().has_unsupported_formatting());

        // Subsequent clean save after sync reports empty strippedCategories and syncedFromOdt == false.
        let post_sync_save = exec(&mut session, "file.save", json!({})).unwrap();
        assert_eq!(post_sync_save.data["syncedFromOdt"], false);
        assert_eq!(post_sync_save.data["strippedCategories"], json!([]));

        // Keep-Standard .docx Save As from an open .odt contains zero ODF entries.
        let keep_docx = dir.path().join("kept.docx");
        assert_keep_standard_docx_from_odt(&mut session, &keep_docx);

        // Non-destructive file.export ODT keeps source_path bound to kept.docx.
        let exported_odt = dir.path().join("exported.odt");
        exec(
            &mut session,
            "file.export",
            json!({ "path": exported_odt.to_string_lossy() }),
        )
        .unwrap();
        assert_eq!(session.lifecycle().source_path, Some(keep_docx));
        assert_eq!(session.lifecycle().opened_format, FormatId::Docx);
        let exp_zip = rocx_store::read_zip_bounded(
            &std::fs::read(&exported_odt).unwrap(),
            &ResourceLimits::DEFAULT,
        )
        .unwrap();
        assert!(exp_zip.get("mimetype").is_some());
        assert!(exp_zip.get("content.xml").is_some());

        verify_save_as_odt_from_lossy_docx(dir.path());
    }

    #[test]
    fn command_panic_rolls_back_package_revision_and_selection_atomically() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let part_id = session.package().main_part_id().clone();
        let p0 = session.store().body().index().paragraphs()[0];

        exec(&mut session, "edit.insertText", json!({ "text": "Stable" })).unwrap();
        let hash_before = canonical_ooxml_hash(
            session
                .package()
                .part(session.package().main_part_id())
                .unwrap(),
        );
        let rev_before = session.snapshot().revision;
        let sel_before = session.selection().clone();
        let can_undo_before = session.store().can_undo();
        let can_redo_before = session.store().can_redo();

        let err = session
            .run_protected_mutation(cmd("test.panic"), |s| {
                s.transact_story(
                    StoryScope::Body,
                    [rocx_store::TreeDocOp::InsertText {
                        paragraph_id: p0,
                        offset: 6,
                        text: " CORRUPT".to_owned(),
                    }],
                    TransactionOptions::interactive(),
                )?;
                s.set_selection(DocumentSelection::collapsed(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 2,
                    },
                ))?;
                s.set_chrome_mode(ChromeMode::ClassicMenus);
                panic!("simulated command handler panic");
            })
            .expect_err("panic must return CommandError::InternalError");

        assert_eq!(err.control_error_code(), ControlErrorCode::InternalError);
        assert_eq!(
            canonical_ooxml_hash(
                session
                    .package()
                    .part(session.package().main_part_id())
                    .unwrap()
            ),
            hash_before
        );
        assert_eq!(session.snapshot().revision, rev_before);
        assert_eq!(session.selection(), &sel_before);
        assert_eq!(session.store().can_undo(), can_undo_before);
        assert_eq!(session.store().can_redo(), can_redo_before);
        assert_eq!(session.chrome_mode(), ChromeMode::ModernRibbon);

        // Prior undo history still works cleanly after caught panic.
        assert!(session.undo().is_some());
        assert_eq!(session.snapshot().word_count, 0);
    }

    #[test]
    fn params_depth_limit_and_hyperlink_and_template_trust_guards_enforce_security() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "Click" })).unwrap();

        // Deeply nested JSON (> 32) rejected as BadRequest.
        let mut deep = json!(1);
        for _ in 0..=MAX_COMMAND_PARAMS_DEPTH {
            deep = json!({ "nested": deep });
        }
        let depth_err = exec(&mut session, "view.zoom_in", deep).expect_err("depth > 32 fails");
        assert_eq!(depth_err.control_error_code(), ControlErrorCode::BadRequest);

        // Hostile hyperlink URLs rejected cleanly.
        let part_id = session.package().main_part_id().clone();
        let p0 = session.store().body().index().paragraphs()[0];
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: p0,
                        utf16_offset: 5,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let js_err = exec(
            &mut session,
            "insert.hyperlink",
            json!({ "url": "java\tscript:alert(1)" }),
        )
        .expect_err("javascript: hyperlink must be rejected");
        assert_eq!(js_err.control_error_code(), ControlErrorCode::Rejected);

        // Safe hyperlink succeeds.
        exec(
            &mut session,
            "insert.hyperlink",
            json!({ "url": "https://example.com/docs" }),
        )
        .unwrap();

        // R9 + R10 proofing: proof.setRunLanguage and proof.ignoreWord / addCustomWord.
        exec(&mut session, "edit.insertText", json!({ "text": " Helo" })).unwrap();
        let spans_before = exec(&mut session, "proof.checkDocument", json!({})).unwrap();
        assert_eq!(spans_before.data["spans"].as_array().unwrap().len(), 1);
        exec(&mut session, "proof.ignoreWord", json!({ "word": "Helo" })).unwrap();
        assert!(session.proof().ignored_words().contains("helo"));
        assert!(session.proof().custom_dictionary().is_empty());
        let spans_after_ignore = exec(&mut session, "proof.checkDocument", json!({})).unwrap();
        assert_eq!(
            spans_after_ignore.data["spans"].as_array().unwrap().len(),
            0
        );

        exec(
            &mut session,
            "proof.setRunLanguage",
            json!({
                "paragraphId": p0.0,
                "start": 0,
                "end": 5,
                "lang": "de-DE",
                "noProof": true
            }),
        )
        .unwrap();
    }

    #[test]
    fn attached_template_call2_trust_policy_enforced_across_open_and_update() {
        let root = TempDirGuard::new("call2");
        let trusted_dir = root.path().join("Templates");
        let untrusted_dir = root.path().join("Untrusted");
        std::fs::create_dir_all(&trusted_dir).unwrap();
        std::fs::create_dir_all(&untrusted_dir).unwrap();

        // Build two distinct templates with distinct styles.
        let mut tpl_store = rocx_store::TreePackageStore::new(embedded_default_normal_dotx());
        let mut tpl_style = StyleDefinition::new(StyleKind::Paragraph, "TplStyle", "TplStyle");
        tpl_style.based_on = Some("Normal".to_owned());
        tpl_store
            .apply_style_op(StyleOp::CreateStyle(tpl_style))
            .unwrap();
        let trusted_tpl = trusted_dir.join("Corp.dotx");
        let untrusted_tpl = untrusted_dir.join("Local.dotx");
        std::fs::write(&trusted_tpl, tpl_store.package().to_bytes().unwrap()).unwrap();
        std::fs::write(&untrusted_tpl, tpl_store.package().to_bytes().unwrap()).unwrap();

        let reg = FormatRegistry::with_builtin_codecs();
        // 1) Document linked to trusted template with updateStylesOnOpen -> AllowAutoUpdate
        let trusted_import = reg
            .import_bytes(
                &FormatId::Dotx,
                &std::fs::read(&trusted_tpl).unwrap(),
                &ImportOptions {
                    source_path: Some(trusted_tpl.clone()),
                    ..ImportOptions::default()
                },
            )
            .unwrap();
        let mut doc_pkg = trusted_import.package;
        // Remove TplStyle from doc_pkg so auto-update re-imports it on open.
        let mut doc_store = rocx_store::TreePackageStore::new(doc_pkg);
        let _ = doc_store.apply_style_op(StyleOp::DeleteStyle {
            style_id: "TplStyle".to_owned(),
        });
        doc_pkg = doc_store.snapshot();
        // Enable updateStylesOnOpen in settings.xml.
        let mut alloc = rocx_store::NodeIdAllocator::new();
        let upd_elem = rocx_store::OoxmlElement {
            id: alloc.alloc(),
            kind: rocx_store::NodeKind::Generic,
            prefix_tag: rocx_store::PrefixTag::W,
            namespace: rocx_store::XmlNamespace::Wml,
            local_name: std::sync::Arc::from("updateStylesOnOpen"),
            meta: None,
            attributes: Box::new([]),
            children: Box::new([]),
        };
        rocx_store::upsert_settings_element(&mut doc_pkg, "updateStylesOnOpen", Some(upd_elem))
            .unwrap();

        let trusted_doc_path = root.path().join("trusted_doc.docx");
        std::fs::write(&trusted_doc_path, doc_pkg.to_bytes().unwrap()).unwrap();

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let open_trusted = exec(
            &mut session,
            "file.open",
            json!({
                "path": trusted_doc_path.to_string_lossy(),
                "templatesDir": trusted_dir.to_string_lossy()
            }),
        )
        .unwrap();
        assert_eq!(open_trusted.data["templateUpdate"]["status"], "updated");
        assert!(get_style(session.package(), "TplStyle").is_some());

        // 2) Document linked to untrusted local template -> PromptUserLocal (requires confirm)
        let untrusted_import = reg
            .import_bytes(
                &FormatId::Dotx,
                &std::fs::read(&untrusted_tpl).unwrap(),
                &ImportOptions {
                    source_path: Some(untrusted_tpl.clone()),
                    ..ImportOptions::default()
                },
            )
            .unwrap();
        let mut u_store = rocx_store::TreePackageStore::new(untrusted_import.package);
        let _ = u_store.apply_style_op(StyleOp::DeleteStyle {
            style_id: "TplStyle".to_owned(),
        });
        let mut u_pkg = u_store.snapshot();
        let upd_elem2 = rocx_store::OoxmlElement {
            id: alloc.alloc(),
            kind: rocx_store::NodeKind::Generic,
            prefix_tag: rocx_store::PrefixTag::W,
            namespace: rocx_store::XmlNamespace::Wml,
            local_name: std::sync::Arc::from("updateStylesOnOpen"),
            meta: None,
            attributes: Box::new([]),
            children: Box::new([]),
        };
        rocx_store::upsert_settings_element(&mut u_pkg, "updateStylesOnOpen", Some(upd_elem2))
            .unwrap();
        let untrusted_doc_path = root.path().join("untrusted_doc.docx");
        std::fs::write(&untrusted_doc_path, u_pkg.to_bytes().unwrap()).unwrap();

        let open_untrusted = exec(
            &mut session,
            "file.open",
            json!({
                "path": untrusted_doc_path.to_string_lossy(),
                "templatesDir": trusted_dir.to_string_lossy()
            }),
        )
        .unwrap();
        assert_eq!(
            open_untrusted.data["templateUpdate"]["status"],
            "requiresConsent"
        );
        assert!(get_style(session.package(), "TplStyle").is_none());

        // Explicit confirm=true imports styles from local template.
        let confirm_out = exec(
            &mut session,
            "file.updateAttachedTemplate",
            json!({
                "templatesDir": trusted_dir.to_string_lossy(),
                "confirm": true
            }),
        )
        .unwrap();
        assert!(confirm_out.changed);
        assert!(get_style(session.package(), "TplStyle").is_some());

        // 3) UNC / remote template targets blocked cleanly even if confirm=true.
        let mut unc_pkg = OoxmlPackage::new_blank();
        let settings_id = rocx_store::ensure_settings_part(&mut unc_pkg).unwrap();
        let rel_id = rocx_store::add_relationship(
            &mut unc_pkg,
            Some(&settings_id),
            rocx_store::REL_TYPE_ATTACHED_TEMPLATE,
            r"\\evil-smb\share\evil.dotx",
            rocx_store::TargetMode::External,
        )
        .unwrap();
        let att_elem = rocx_store::OoxmlElement {
            id: alloc.alloc(),
            kind: rocx_store::NodeKind::Generic,
            prefix_tag: rocx_store::PrefixTag::W,
            namespace: rocx_store::XmlNamespace::Wml,
            local_name: std::sync::Arc::from("attachedTemplate"),
            meta: None,
            attributes: Box::new([rocx_store::OoxmlAttribute::new(
                rocx_store::XmlNamespace::Rels,
                "id",
                Some(std::sync::Arc::from("r")),
                rel_id,
            )]),
            children: Box::new([]),
        };
        let upd_elem3 = rocx_store::OoxmlElement {
            id: alloc.alloc(),
            kind: rocx_store::NodeKind::Generic,
            prefix_tag: rocx_store::PrefixTag::W,
            namespace: rocx_store::XmlNamespace::Wml,
            local_name: std::sync::Arc::from("updateStylesOnOpen"),
            meta: None,
            attributes: Box::new([]),
            children: Box::new([]),
        };
        rocx_store::upsert_settings_element(&mut unc_pkg, "attachedTemplate", Some(att_elem))
            .unwrap();
        rocx_store::upsert_settings_element(&mut unc_pkg, "updateStylesOnOpen", Some(upd_elem3))
            .unwrap();

        let mut unc_session =
            EditorSession::from_package(unc_pkg, None, SessionConfig::default()).unwrap();
        let unc_err = exec(
            &mut unc_session,
            "file.updateAttachedTemplate",
            json!({
                "templatesDir": trusted_dir.to_string_lossy(),
                "confirm": true
            }),
        )
        .expect_err("UNC template must be blocked");
        assert_eq!(unc_err.control_error_code(), ControlErrorCode::Rejected);
    }

    #[test]
    fn formatting_preserves_d8_props_and_section_and_list_commands_work() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let part_id = session.package().main_part_id().clone();
        let p0 = session.store().body().index().paragraphs()[0];

        exec(&mut session, "text.bold", json!({ "value": true })).unwrap();
        assert!(session.can_execute(&cmd("text.bold")).active);
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "BoldText" }),
        )
        .unwrap();

        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 4,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        exec(&mut session, "text.fontSize", json!({ "sizePt": 16.0 })).unwrap();
        exec(
            &mut session,
            "text.fontFamily",
            json!({ "family": "Calibri" }),
        )
        .unwrap();
        exec(&mut session, "text.color", json!({ "color": "#1A2B3C" })).unwrap();
        exec(&mut session, "text.highlight", json!({ "color": "yellow" })).unwrap();
        exec(&mut session, "text.underline", json!({ "value": "double" })).unwrap();
        exec(&mut session, "text.italic", json!({})).unwrap();
        exec(&mut session, "text.strike", json!({})).unwrap();
        exec(&mut session, "text.subscript", json!({})).unwrap();
        exec(&mut session, "text.superscript", json!({ "value": false })).unwrap();
        assert!(session.can_execute(&cmd("text.bold")).active);

        exec(
            &mut session,
            "paragraph.lineSpacing",
            json!({ "multiple": 1.5 }),
        )
        .unwrap();
        exec(
            &mut session,
            "paragraph.indent",
            json!({ "leftTwips": 720 }),
        )
        .unwrap();
        exec(
            &mut session,
            "paragraph.shading",
            json!({ "fill": "EEEEEE" }),
        )
        .unwrap();
        exec(&mut session, "paragraph.contextualSpacing", json!({})).unwrap();
        exec(
            &mut session,
            "paragraph.borders",
            json!({
                "edges": [{ "edge": "bottom", "val": "single", "sizeEighthsPt": 6 }]
            }),
        )
        .unwrap();

        exec(
            &mut session,
            "paragraph.listToggle",
            json!({ "kind": "bullet" }),
        )
        .unwrap();
        assert_eq!(
            session
                .can_execute(&cmd("paragraph.listLevelUp"))
                .reason_key,
            Some("disabledReason.outermostLevel")
        );
        exec(&mut session, "paragraph.listLevelDown", json!({})).unwrap();
        exec(&mut session, "paragraph.listLevelUp", json!({})).unwrap();
        exec(&mut session, "paragraph.listToggle", json!({})).unwrap();

        exec(&mut session, "section.pageSize", json!({ "preset": "a4" })).unwrap();
        exec(
            &mut session,
            "section.orientation",
            json!({ "orientation": "landscape" }),
        )
        .unwrap();
        exec(
            &mut session,
            "section.margins",
            json!({ "topTwips": 720, "leftTwips": 1440 }),
        )
        .unwrap();
        exec(&mut session, "section.continuousBreak", json!({})).unwrap();
        exec(&mut session, "section.pageBreak", json!({})).unwrap();
        exec(&mut session, "text.clearFormatting", json!({})).unwrap();
    }

    #[test]
    fn editing_navigation_ime_and_format_painter_commands_succeed() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let part_id = session.package().main_part_id().clone();
        let p0 = session.store().body().index().paragraphs()[0];

        exec(&mut session, "edit.insertText", json!({ "text": "Alpha" })).unwrap();
        exec(&mut session, "edit.insertTab", json!({})).unwrap();
        exec(&mut session, "edit.insertHardBreak", json!({})).unwrap();
        let sp = exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
        assert!(sp.data["paragraphId"].as_u64().is_some());
        exec(&mut session, "edit.insertText", json!({ "text": "Beta" })).unwrap();
        exec(&mut session, "edit.deleteForward", json!({})).unwrap();
        exec(
            &mut session,
            "edit.moveCaret",
            json!({ "unit": "word", "direction": "left" }),
        )
        .unwrap();
        exec(&mut session, "edit.deleteBackward", json!({})).unwrap();
        exec(&mut session, "edit.insertPageBreak", json!({})).unwrap();
        exec(&mut session, "edit.selectAll", json!({})).unwrap();

        assert_eq!(
            session
                .can_execute(&cmd("edit.formatPainterApply"))
                .reason_key,
            Some("disabledReason.noCopiedFormatting")
        );
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        exec(&mut session, "edit.formatPainterToggle", json!({})).unwrap();
        exec(&mut session, "edit.formatPainterApply", json!({})).unwrap();

        exec(&mut session, "ime.start", json!({})).unwrap();
        exec(
            &mut session,
            "ime.update",
            json!({ "text": "ni", "cursorUtf16": 2 }),
        )
        .unwrap();
        exec(&mut session, "ime.commit", json!({ "text": "你好" })).unwrap();
        exec(&mut session, "ime.start", json!({})).unwrap();
        exec(&mut session, "ime.cancel", json!({})).unwrap();
    }

    #[test]
    fn structure_table_insert_and_image_commands_succeed() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "Anchor" })).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();

        let tbl = exec(
            &mut session,
            "table.insert",
            json!({ "rows": 2, "cols": 2 }),
        )
        .unwrap();
        let table_id = tbl.data["tableId"].as_u64().unwrap();
        let cells: Vec<u64> = tbl.data["cellIds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap())
            .collect();
        exec(
            &mut session,
            "table.insertRow",
            json!({ "tableId": table_id, "rowIndex": 1 }),
        )
        .unwrap();
        exec(
            &mut session,
            "table.insertColumn",
            json!({ "tableId": table_id, "colIndex": 1 }),
        )
        .unwrap();
        exec(
            &mut session,
            "table.columnWidths",
            json!({ "tableId": table_id, "widthsTwips": [2000, 2000, 2000] }),
        )
        .unwrap();
        exec(
            &mut session,
            "table.cellFill",
            json!({ "cellIds": [cells[0]], "fillHex": "FAFAFA" }),
        )
        .unwrap();
        exec(
            &mut session,
            "table.cellAlign",
            json!({ "cellIds": [cells[0]], "align": "center" }),
        )
        .unwrap();
        exec(
            &mut session,
            "table.properties",
            json!({ "tableId": table_id, "alignment": "center", "headerRowCount": 1 }),
        )
        .unwrap();
        exec(
            &mut session,
            "table.splitCell",
            json!({ "cellId": cells[2], "rows": 1, "cols": 2 }),
        )
        .unwrap();

        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 6,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        let link = exec(
            &mut session,
            "insert.hyperlink",
            json!({ "url": "https://example.org" }),
        )
        .unwrap();
        exec(
            &mut session,
            "insert.removeHyperlink",
            json!({ "hyperlinkId": link.data["hyperlinkId"] }),
        )
        .unwrap();
        exec(
            &mut session,
            "insert.bookmark",
            json!({ "name": "sec_one" }),
        )
        .unwrap();
        exec(
            &mut session,
            "insert.deleteBookmark",
            json!({ "name": "sec_one" }),
        )
        .unwrap();

        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id,
                    paragraph_id: p0,
                    utf16_offset: 6,
                },
            ))
            .unwrap();
        exec(&mut session, "insert.pageField", json!({ "kind": "page" })).unwrap();
        let eq = exec(
            &mut session,
            "insert.equation",
            json!({ "linearText": "a+b=c" }),
        )
        .unwrap();
        exec(
            &mut session,
            "insert.removeEquation",
            json!({ "equationId": eq.data["equationId"] }),
        )
        .unwrap();
        exec(&mut session, "insert.toc", json!({ "headingMaxLevel": 2 })).unwrap();
        exec(
            &mut session,
            "insert.watermark",
            json!({ "spec": "text", "text": "DRAFT" }),
        )
        .unwrap();
        exec(
            &mut session,
            "insert.headerFooter",
            json!({ "action": "create", "kind": "footer", "type": "default" }),
        )
        .unwrap();
        exec(
            &mut session,
            "insert.footnote",
            json!({ "text": "Footnote note" }),
        )
        .unwrap();
        exec(
            &mut session,
            "insert.endnote",
            json!({ "text": "Endnote note" }),
        )
        .unwrap();
        exec(
            &mut session,
            "insert.contentControl",
            json!({ "kind": "plainText", "alias": "Title", "inline": false }),
        )
        .unwrap();
        exec(
            &mut session,
            "insert.setContentControlValue",
            json!({ "value": "Updated" }),
        )
        .unwrap();

        // 1x1 PNG in base64
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let img = exec(
            &mut session,
            "image.insert",
            json!({ "bytesBase64": png_b64, "contentType": "image/png" }),
        )
        .unwrap();
        let drawing_id = img.data["drawingId"].as_u64().unwrap();
        exec(
            &mut session,
            "image.resize",
            json!({ "drawingId": drawing_id, "widthEmu": 1_828_800, "heightEmu": 914_400 }),
        )
        .unwrap();
        exec(
            &mut session,
            "image.crop",
            json!({ "drawingId": drawing_id, "left": 5000, "top": 0, "right": 5000, "bottom": 0 }),
        )
        .unwrap();
        exec(
            &mut session,
            "image.wrap",
            json!({ "drawingId": drawing_id, "mode": "square" }),
        )
        .unwrap();
        exec(
            &mut session,
            "image.transform",
            json!({ "drawingId": drawing_id, "flipH": true }),
        )
        .unwrap();
        assert_eq!(
            exec(
                &mut session,
                "image.metadata",
                json!({ "drawingId": drawing_id, "hyperlink": "javascript:alert(1)" })
            )
            .expect_err("unsafe drawing link rejected")
            .control_error_code(),
            ControlErrorCode::Rejected
        );
        exec(
            &mut session,
            "image.delete",
            json!({ "drawingId": drawing_id }),
        )
        .unwrap();
    }

    #[test]
    fn style_proofing_r9_r10_and_lifecycle_view_commands_succeed() {
        let dir = TempDirGuard::new("style_view");
        let tpl_path = dir.path().join("Extra.dotx");
        let mut tpl = rocx_store::TreePackageStore::new(embedded_default_normal_dotx());
        tpl.apply_style_op(StyleOp::CreateStyle(StyleDefinition::new(
            StyleKind::Paragraph,
            "BrandBody",
            "Brand Body",
        )))
        .unwrap();
        std::fs::write(&tpl_path, tpl.package().to_bytes().unwrap()).unwrap();

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        exec(
            &mut session,
            "style.importFromTemplate",
            json!({ "path": tpl_path.to_string_lossy() }),
        )
        .unwrap();
        exec(
            &mut session,
            "style.rename",
            json!({ "styleId": "BrandBody", "newName": "Brand Text" }),
        )
        .unwrap();
        let got = exec(&mut session, "style.get", json!({ "styleId": "BrandBody" })).unwrap();
        assert_eq!(got.data["style"]["name"], "Brand Text");
        let list = exec(&mut session, "style.list", json!({ "kind": "paragraph" })).unwrap();
        assert!(!list.data["styles"].as_array().unwrap().is_empty());
        exec(
            &mut session,
            "style.delete",
            json!({ "styleId": "BrandBody" }),
        )
        .unwrap();

        exec(&mut session, "edit.insertText", json!({ "text": "Helo" })).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let sugg = exec(&mut session, "proof.suggestionsAtCaret", json!({})).unwrap();
        assert!(!sugg.data["suggestions"].as_array().unwrap().is_empty());
        exec(
            &mut session,
            "proof.addCustomWord",
            json!({ "word": "Helo" }),
        )
        .unwrap();
        assert!(session.proof().custom_dictionary().contains("helo"));

        let bad_lang = exec(
            &mut session,
            "proof.setRunLanguage",
            json!({
                "paragraphId": p0.0, "start": 0, "end": 4, "lang": "123_invalid"
            }),
        )
        .expect_err("invalid BCP-47 rejected");
        assert_eq!(bad_lang.control_error_code(), ControlErrorCode::BadRequest);

        exec(
            &mut session,
            "view.chrome_mode",
            json!({ "mode": "classicMenus" }),
        )
        .unwrap();
        assert_eq!(session.chrome_mode(), ChromeMode::ClassicMenus);
        exec(
            &mut session,
            "view.direction",
            json!({ "direction": "rtl" }),
        )
        .unwrap();
        exec(&mut session, "view.set_zoom", json!({ "zoom": 1.25 })).unwrap();
        exec(&mut session, "view.zoom_in", json!({})).unwrap();
        exec(&mut session, "view.zoom_out", json!({})).unwrap();
        let clamped = exec(&mut session, "view.set_zoom", json!({ "zoom": 99.0 })).unwrap();
        assert!((clamped.snapshot.zoom - 6.0).abs() < f64::EPSILON);
        assert_eq!(
            exec(&mut session, "view.set_zoom", json!({ "zoom": "invalid" }))
                .expect_err("non-numeric zoom")
                .control_error_code(),
            ControlErrorCode::BadRequest
        );
        exec(&mut session, "file.newFromTemplate", json!({})).unwrap();
        exec(&mut session, "file.newBlank", json!({})).unwrap();
    }

    #[test]
    fn builtin_registry_metadata_is_deterministic_and_handles_all_commands_cleanly() {
        let registry = CommandRegistry::default_builtin();
        let ids: Vec<&'static str> = registry.iter_meta().map(|m| m.id).collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        assert_eq!(ids, sorted);
        assert!(ids.len() >= 90);

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        for id in &ids {
            let _state = session.can_execute(&cmd(id));
            let err =
                exec(&mut session, id, json!([1, 2, 3])).expect_err("non-object params rejected");
            assert_eq!(err.control_error_code(), ControlErrorCode::BadRequest);
        }
        assert_eq!(
            session.can_execute(&cmd("nonexistent.action")).reason_key,
            Some("disabledReason.notWired")
        );
        assert_eq!(validate_fs_path_unc_check(), ControlErrorCode::Rejected);
    }

    fn validate_fs_path_unc_check() -> ControlErrorCode {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        exec(
            &mut session,
            "file.open",
            json!({ "path": r"\\evil-smb\share\x.docx" }),
        )
        .expect_err("UNC rejected")
        .control_error_code()
    }

    fn build_session_with_body_xml(body_inner: &str, settings_inner: &str) -> EditorSession {
        let ct = format!(
            r#"<Types xmlns="{}"><Default Extension="rels" ContentType="{}"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="{}"/><Override PartName="/word/styles.xml" ContentType="{}"/><Override PartName="/word/settings.xml" ContentType="{}"/></Types>"#,
            rocx_store::OPC_CONTENT_TYPES_NS,
            rocx_store::CONTENT_TYPE_RELS,
            rocx_store::CONTENT_TYPE_DOCUMENT_MAIN,
            rocx_store::CONTENT_TYPE_STYLES,
            rocx_store::CONTENT_TYPE_SETTINGS
        );
        let root_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="word/document.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_OFFICE_DOCUMENT
        );
        let doc_rels = format!(
            r#"<Relationships xmlns="{}"><Relationship Id="rId1" Type="{}" Target="styles.xml"/><Relationship Id="rId2" Type="{}" Target="settings.xml"/></Relationships>"#,
            rocx_store::OPC_RELS_NS,
            rocx_store::REL_TYPE_STYLES,
            rocx_store::REL_TYPE_SETTINGS
        );
        let doc_xml = format!(
            r#"<w:document xmlns:w="{}"><w:body>{body_inner}</w:body></w:document>"#,
            rocx_store::WML_NS
        );
        let styles = format!(r#"<w:styles xmlns:w="{}"/>"#, rocx_store::WML_NS);
        let settings = format!(
            r#"<w:settings xmlns:w="{}">{settings_inner}</w:settings>"#,
            rocx_store::WML_NS
        );
        let bytes = rocx_store::write_zip_deterministic(&[
            ("[Content_Types].xml".to_owned(), ct.as_bytes()),
            ("_rels/.rels".to_owned(), root_rels.as_bytes()),
            (
                "word/_rels/document.xml.rels".to_owned(),
                doc_rels.as_bytes(),
            ),
            ("word/document.xml".to_owned(), doc_xml.as_bytes()),
            ("word/styles.xml".to_owned(), styles.as_bytes()),
            ("word/settings.xml".to_owned(), settings.as_bytes()),
        ])
        .unwrap();
        let (pkg, _) = OoxmlPackage::from_bytes(&bytes, &ResourceLimits::DEFAULT).unwrap();
        EditorSession::from_package(pkg, None, SessionConfig::default()).unwrap()
    }

    fn build_session_with_settings(doc_text: &str, settings_inner: &str) -> EditorSession {
        let body_inner = format!(r#"<w:p><w:r><w:t>{doc_text}</w:t></w:r></w:p>"#);
        build_session_with_body_xml(&body_inner, settings_inner)
    }

    fn write_test_dotx(path: &Path, style_id: &str) {
        let mut tpl_store = rocx_store::TreePackageStore::new(embedded_default_normal_dotx());
        let mut style = StyleDefinition::new(StyleKind::Paragraph, style_id, style_id);
        style.based_on = Some("Normal".to_owned());
        tpl_store
            .apply_style_op(StyleOp::CreateStyle(style))
            .unwrap();
        std::fs::write(path, tpl_store.package().to_bytes().unwrap()).unwrap();
    }

    #[cfg(windows)]
    fn create_dir_link(target_dir: &Path, link_dir: &Path) {
        let status = std::process::Command::new("cmd")
            .args([
                "/C",
                "mklink",
                "/J",
                &link_dir.to_string_lossy(),
                &target_dir.to_string_lossy(),
            ])
            .output()
            .expect("invoke mklink /J");
        assert!(
            status.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }

    #[cfg(unix)]
    fn create_dir_link(target_dir: &Path, link_dir: &Path) {
        std::os::unix::fs::symlink(target_dir, link_dir).expect("create symlink");
    }

    #[test]
    fn file_new_from_template_and_open_dotx_and_pdf_lifecycle_work() {
        let dir = TempDirGuard::new("open_dotx_pdf");
        let dotx_path = dir.path().join("Letter.dotx");
        write_test_dotx(&dotx_path, "TemplateMark");

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "Hello PDF" }),
        )
        .unwrap();
        let pdf_path = dir.path().join("sample.pdf");
        exec(
            &mut session,
            "file.export",
            json!({ "path": pdf_path.to_string_lossy(), "format": "pdf" }),
        )
        .unwrap();

        // Explicit .dotx path in file.newFromTemplate preserves PackageKind::Template on import.
        exec(
            &mut session,
            "file.newFromTemplate",
            json!({ "path": dotx_path.to_string_lossy() }),
        )
        .unwrap();
        assert!(session.requires_save_as());
        assert_eq!(session.lifecycle().source_path, None);
        assert_eq!(session.lifecycle().opened_format, FormatId::Docx);
        assert_eq!(
            session.package().package_kind(),
            rocx_store::PackageKind::Document
        );
        assert!(get_style(session.package(), "TemplateMark").is_some());
        let save_new =
            exec(&mut session, "file.save", json!({})).expect_err("must require Save As");
        assert_eq!(save_new.control_error_code(), ControlErrorCode::Rejected);

        // Opening .pdf produces a lossy document requiring Save As (.docx).
        let open_pdf = exec(
            &mut session,
            "file.open",
            json!({ "path": pdf_path.to_string_lossy(), "format": "pdf" }),
        )
        .unwrap();
        assert!(open_pdf.snapshot.lossy_source);
        assert!(open_pdf.snapshot.requires_save_as);
        assert_eq!(open_pdf.snapshot.source_path, None);
        assert_eq!(session.lifecycle().opened_format, FormatId::Pdf);
        let save_pdf = exec(&mut session, "file.save", json!({})).expect_err("pdf save blocked");
        assert_eq!(save_pdf.control_error_code(), ControlErrorCode::Rejected);

        // Default file.open on .dotx edits the template directly.
        exec(
            &mut session,
            "file.open",
            json!({ "path": dotx_path.to_string_lossy() }),
        )
        .unwrap();
        assert!(!session.requires_save_as());
        assert_eq!(session.lifecycle().opened_format, FormatId::Dotx);
        assert_eq!(session.lifecycle().source_path, Some(dotx_path.clone()));
        assert_eq!(
            session.package().package_kind(),
            rocx_store::PackageKind::Template
        );

        // Explicit templateMode: "newDocument" starts an untitled .docx from the template.
        exec(
            &mut session,
            "file.open",
            json!({
                "path": dotx_path.to_string_lossy(),
                "templateMode": "newDocument"
            }),
        )
        .unwrap();
        assert!(session.requires_save_as());
        assert_eq!(session.lifecycle().source_path, None);
        assert_eq!(session.lifecycle().opened_format, FormatId::Docx);
        assert_eq!(
            session.package().package_kind(),
            rocx_store::PackageKind::Document
        );

        let bad_mode = exec(
            &mut session,
            "file.open",
            json!({ "path": dotx_path.to_string_lossy(), "templateMode": "invalid" }),
        )
        .expect_err("invalid templateMode rejected");
        assert_eq!(bad_mode.control_error_code(), ControlErrorCode::BadRequest);
    }

    #[test]
    fn attached_template_symlink_escape_rejected_under_auto_update() {
        let root = TempDirGuard::new("tpl_escape");
        let trusted_dir = root.path().join("Trusted");
        let outside_dir = root.path().join("Outside");
        std::fs::create_dir_all(&trusted_dir).unwrap();
        std::fs::create_dir_all(&outside_dir).unwrap();

        let outside_tpl = outside_dir.join("Secret.dotx");
        write_test_dotx(&outside_tpl, "EscapeStyle");

        let link_dir = trusted_dir.join("escape_link");
        create_dir_link(&outside_dir, &link_dir);
        let escape_tpl = link_dir.join("Secret.dotx");

        let reg = FormatRegistry::with_builtin_codecs();
        let imported = reg
            .import_bytes(
                &FormatId::Dotx,
                &std::fs::read(&outside_tpl).unwrap(),
                &ImportOptions {
                    source_path: Some(escape_tpl),
                    ..ImportOptions::default()
                },
            )
            .unwrap();
        let mut doc_store = rocx_store::TreePackageStore::new(imported.package);
        let _ = doc_store.apply_style_op(StyleOp::DeleteStyle {
            style_id: "EscapeStyle".to_owned(),
        });

        let mut session =
            EditorSession::from_package(doc_store.snapshot(), None, SessionConfig::default())
                .unwrap();
        let err = exec(
            &mut session,
            "file.updateAttachedTemplate",
            json!({ "templatesDir": trusted_dir.to_string_lossy() }),
        )
        .expect_err("junction/symlink escape must reject even under AllowAutoUpdate");
        assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
        assert!(get_style(session.package(), "EscapeStyle").is_none());
    }

    #[test]
    fn restricted_to_tracked_changes_and_readonly_block_ime_start_and_mutations() {
        let registry = CommandRegistry::default_builtin();
        assert!(registry.meta("ime.start").unwrap().mutates_document);

        let mut tracked_session = build_session_with_settings(
            "Protected",
            r#"<w:documentProtection w:edit="trackedChanges" w:enforcement="1"/>"#,
        );
        for tracked_ok in ["edit.insertText", "text.bold", "ime.start"] {
            assert!(
                tracked_session.can_execute(&cmd(tracked_ok)).enabled,
                "trackedChanges protection allows tracked `{tracked_ok}`"
            );
        }
        exec(&mut tracked_session, "ime.start", json!({})).unwrap();
        exec(
            &mut tracked_session,
            "ime.update",
            json!({ "text": "に", "cursorUtf16": 1 }),
        )
        .unwrap();
        exec(&mut tracked_session, "ime.commit", json!({ "text": "日" })).unwrap();
        assert!(
            rocx_review::RevisionInventory::scan(tracked_session.package())
                .unwrap()
                .groups
                .iter()
                .any(|g| g.primary_kind == rocx_contracts::RevisionKind::Insertion)
        );
        exec(&mut tracked_session, "edit.undo", json!({})).unwrap();
        assert_eq!(
            rocx_store::project_final_paragraph_text(
                rocx_store::ops::find_element_in_part(
                    tracked_session.package().main_part(),
                    tracked_session.store().body().index().paragraphs()[0],
                )
                .unwrap(),
            ),
            "Protected"
        );

        for id_str in ["table.insertRow", "edit.insertPageBreak"] {
            let state = tracked_session.can_execute(&cmd(id_str));
            assert!(!state.enabled);
            assert_eq!(state.reason_key, Some("disabledReason.trackedOnly"));
            let err = exec(&mut tracked_session, id_str, json!({}))
                .expect_err("documentProtection trackedChanges blocks structural ops");
            assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
        }

        for blocked_mode in ["readOnly", "comments", "forms"] {
            let mut ro_session = build_session_with_settings(
                "Viewing",
                &format!(r#"<w:documentProtection w:edit="{blocked_mode}" w:enforcement="1"/>"#),
            );
            assert_eq!(
                ro_session.can_execute(&cmd("ime.start")).reason_key,
                Some("disabledReason.viewing"),
                "{blocked_mode} must report disabledReason.viewing for ime.start"
            );
            let err_collapsed = exec(&mut ro_session, "ime.start", json!({}))
                .expect_err("collapsed ime.start blocked under protected mode");
            assert_eq!(
                err_collapsed.control_error_code(),
                ControlErrorCode::Rejected
            );

            let part_id = ro_session.package().main_part_id().clone();
            let p0 = ro_session.store().body().index().paragraphs()[0];
            ro_session
                .set_selection(
                    DocumentSelection::new(
                        StoryScope::Body,
                        CaretPosition {
                            part_id: part_id.clone(),
                            paragraph_id: p0,
                            utf16_offset: 0,
                        },
                        CaretPosition {
                            part_id,
                            paragraph_id: p0,
                            utf16_offset: 4,
                        },
                    )
                    .unwrap(),
                )
                .unwrap();
            let err_ranged = exec(&mut ro_session, "ime.start", json!({}))
                .expect_err("ranged ime.start blocked under protected mode");
            assert_eq!(err_ranged.control_error_code(), ControlErrorCode::Rejected);
        }
    }

    #[test]
    fn inline_drawing_and_note_reference_preserve_utf16_formatting_offsets() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let part_id = session.package().main_part_id().clone();
        let p0 = session.store().body().index().paragraphs()[0];
        exec(&mut session, "edit.insertText", json!({ "text": "A" })).unwrap();

        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        exec(
            &mut session,
            "image.insert",
            json!({ "bytesBase64": png_b64, "contentType": "image/png" }),
        )
        .unwrap();
        // Advance caret past A (1) + inline Drawing (1) = offset 2.
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 2,
                },
            ))
            .unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "B" })).unwrap();

        let sel_b = DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 2,
            },
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 3,
            },
        )
        .unwrap();
        session.set_selection(sel_b.clone()).unwrap();
        exec(&mut session, "text.bold", json!({})).unwrap();
        assert!(session.can_execute(&cmd("text.bold")).active);

        // Copy formatting from "B" (offset 2..3) and apply to "A" (offset 0..1).
        exec(&mut session, "edit.formatPainterToggle", json!({})).unwrap();
        let sel_a = DocumentSelection::new(
            StoryScope::Body,
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 0,
            },
            CaretPosition {
                part_id: part_id.clone(),
                paragraph_id: p0,
                utf16_offset: 1,
            },
        )
        .unwrap();
        session.set_selection(sel_a).unwrap();
        assert!(!session.can_execute(&cmd("text.bold")).active);
        exec(&mut session, "edit.formatPainterApply", json!({})).unwrap();
        assert!(session.can_execute(&cmd("text.bold")).active);

        // Insert a footnote reference atom at offset 3 and "C" at offset 4..5.
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 3,
                },
            ))
            .unwrap();
        exec(&mut session, "insert.footnote", json!({ "text": "Ref" })).unwrap();
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p0,
                    utf16_offset: 4,
                },
            ))
            .unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "C" })).unwrap();
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 4,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: p0,
                        utf16_offset: 5,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        exec(&mut session, "text.italic", json!({})).unwrap();
        assert!(session.can_execute(&cmd("text.italic")).active);
        session.set_selection(sel_b).unwrap();
        assert!(!session.can_execute(&cmd("text.italic")).active);

        // Paragraph containing <w:softHyphen/> counts softHyphen as 1 UTF-16 unit cleanly.
        let mut sh_session = build_session_with_body_xml(
            r#"<w:p><w:r><w:t>A</w:t><w:softHyphen/></w:r><w:r><w:t>B</w:t></w:r></w:p>"#,
            "",
        );
        let sh_part = sh_session.package().main_part_id().clone();
        let sh_p0 = sh_session.store().body().index().paragraphs()[0];
        sh_session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: sh_part.clone(),
                        paragraph_id: sh_p0,
                        utf16_offset: 2,
                    },
                    CaretPosition {
                        part_id: sh_part.clone(),
                        paragraph_id: sh_p0,
                        utf16_offset: 3,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        exec(&mut sh_session, "text.bold", json!({})).unwrap();
        assert!(sh_session.can_execute(&cmd("text.bold")).active);
        sh_session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: sh_part.clone(),
                        paragraph_id: sh_p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: sh_part,
                        paragraph_id: sh_p0,
                        utf16_offset: 1,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        assert!(!sh_session.can_execute(&cmd("text.bold")).active);
    }

    #[test]
    fn mutation_rollback_restores_proof_dictionaries_and_painter_skips_empty_numpr() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        exec(
            &mut session,
            "proof.addCustomWord",
            json!({ "word": "KeepCustom" }),
        )
        .unwrap();
        exec(
            &mut session,
            "proof.ignoreWord",
            json!({ "word": "KeepIgnore" }),
        )
        .unwrap();

        let _ = session.run_protected_mutation(cmd("test.err"), |s| {
            s.proof_mut().add_custom_word("DropErr");
            s.proof_mut().ignore_word("DropErrIgnore");
            Err(CommandError::BadRequest("simulated error".to_owned()))
        });
        assert!(!session.proof().custom_dictionary().contains("droperr"));
        assert!(!session.proof().ignored_words().contains("droperrignore"));

        let _ = session.run_protected_mutation(cmd("test.panic"), |s| {
            s.proof_mut().add_custom_word("DropPanic");
            s.proof_mut().ignore_word("DropPanicIgnore");
            panic!("simulated proof panic");
        });
        assert!(session.proof().custom_dictionary().contains("keepcustom"));
        assert!(session.proof().ignored_words().contains("keepignore"));
        assert!(!session.proof().custom_dictionary().contains("droppanic"));
        assert!(!session.proof().ignored_words().contains("droppanicignore"));

        // Format painter on a bulleted paragraph must not copy numPr or write empty <w:numPr/>.
        exec(&mut session, "edit.insertText", json!({ "text": "One" })).unwrap();
        let part_id = session.package().main_part_id().clone();
        let p0 = session.store().body().index().paragraphs()[0];
        exec(
            &mut session,
            "paragraph.listToggle",
            json!({ "kind": "bullet" }),
        )
        .unwrap();
        exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
        exec(&mut session, "paragraph.listToggle", json!({})).unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "Two" })).unwrap();
        let p1 = session.store().body().index().paragraphs()[1];

        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 3,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        exec(&mut session, "text.bold", json!({})).unwrap();
        exec(&mut session, "edit.formatPainterToggle", json!({})).unwrap();
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p1,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id,
                        paragraph_id: p1,
                        utf16_offset: 3,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        exec(&mut session, "edit.formatPainterApply", json!({})).unwrap();
        assert!(session.can_execute(&cmd("text.bold")).active);
        let p1_elem =
            rocx_store::ops::find_element_in_part(session.package().main_part(), p1).unwrap();
        let ppr = p1_elem
            .children
            .iter()
            .filter_map(|c| match c {
                rocx_store::OoxmlNode::Element(el) if el.local_name.as_ref() == "pPr" => Some(el),
                _ => None,
            })
            .next();
        if let Some(ppr) = ppr {
            assert!(
                !ppr.children
                    .iter()
                    .any(|c| matches!(c, rocx_store::OoxmlNode::Element(el) if matches!(el.local_name.as_ref(), "numPr" | "tabs"))),
                "format painter must not synthesize numPr or tabs onto target paragraph"
            );
        }
    }

    #[test]
    fn image_anchor_alignment_and_bounded_u32_validation() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let anchor_ok = exec(
            &mut session,
            "image.insert",
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "anchor": { "alignH": "right", "alignV": "bottom", "mode": "square" }
            }),
        )
        .unwrap();
        assert!(anchor_ok.changed);

        let anchor_bad = exec(
            &mut session,
            "image.insert",
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "anchor": { "alignH": "diagonal", "mode": "square" }
            }),
        )
        .expect_err("invalid alignH rejected");
        assert_eq!(
            anchor_bad.control_error_code(),
            ControlErrorCode::BadRequest
        );

        let neg_sz = exec(
            &mut session,
            "paragraph.borders",
            json!({
                "edges": [{ "edge": "bottom", "val": "single", "sizeEighthsPt": -1 }]
            }),
        )
        .expect_err("negative u32 border size rejected");
        assert_eq!(neg_sz.control_error_code(), ControlErrorCode::BadRequest);

        let tbl = exec(
            &mut session,
            "table.insert",
            json!({ "rows": 1, "cols": 1 }),
        )
        .unwrap();
        let overflow_sz = exec(
            &mut session,
            "table.cellBorders",
            json!({
                "cellIds": tbl.data["cellIds"],
                "borders": [{ "edge": "top", "val": "single", "sizeEighthsPt": 4_294_967_296_u64 }]
            }),
        )
        .expect_err("u32 overflow border size rejected");
        assert_eq!(
            overflow_sz.control_error_code(),
            ControlErrorCode::BadRequest
        );
    }

    fn para_text(session: &EditorSession, pid: rocx_contracts::NodeId) -> String {
        let elem =
            rocx_store::ops::find_element_in_part(session.package().main_part(), pid).unwrap();
        project_final_paragraph_text(elem)
    }

    #[test]
    fn clipboard_and_search_commands_copy_cut_paste_find_replace_and_word_count() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let p0 = session.store().body().index().paragraphs()[0];
        let part_id = session.package().main_part_id().clone();

        // Collapsed caret disables edit.copy / edit.cut, enables doc.find / doc.wordCount / edit.paste.
        assert!(!session.can_execute(&cmd("edit.copy")).enabled);
        assert!(!session.can_execute(&cmd("edit.cut")).enabled);
        assert!(session.can_execute(&cmd("edit.paste")).enabled);
        assert!(session.can_execute(&cmd("doc.find")).enabled);
        assert!(session.can_execute(&cmd("doc.wordCount")).enabled);

        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "alpha beta alpha" }),
        )
        .unwrap();
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 6,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 10,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        exec(&mut session, "text.bold", json!({ "value": true })).unwrap();
        assert!(session.can_execute(&cmd("edit.copy")).enabled);
        assert!(session.can_execute(&cmd("edit.cut")).enabled);

        let copied = exec(&mut session, "edit.copy", json!({})).unwrap();
        assert!(!copied.changed);
        assert_eq!(copied.data["plainText"], "beta");
        assert!(session.last_clipboard().is_some());

        let cut = exec(&mut session, "edit.cut", json!({})).unwrap();
        assert!(cut.changed);
        assert_eq!(para_text(&session, p0), "alpha  alpha");

        let pasted = exec(&mut session, "edit.paste", json!({})).unwrap();
        assert!(pasted.changed);
        assert_eq!(para_text(&session, p0), "alpha beta alpha");

        // doc.find + doc.replace + doc.replaceAll + doc.wordCount.
        let found = exec(&mut session, "doc.find", json!({ "query": "alpha" })).unwrap();
        assert_eq!(found.data["totalMatches"], 2);
        let replaced = exec(
            &mut session,
            "doc.replace",
            json!({ "query": "alpha", "replacement": "omega" }),
        )
        .unwrap();
        assert_eq!(replaced.data["replaced"], true);

        let all = exec(
            &mut session,
            "doc.replaceAll",
            json!({ "query": "omega", "replacement": "zeta" }),
        )
        .unwrap();
        assert_eq!(all.data["replacedCount"], 1);
        assert!(session.undo().is_some());

        let wc = exec(&mut session, "doc.wordCount", json!({})).unwrap();
        assert_eq!(wc.data["words"], 3);
    }

    fn assert_protected_clipboard_search(
        mut session: EditorSession,
        expected_reason: &'static str,
    ) {
        let p0 = session.store().body().index().paragraphs()[0];
        let part = session.package().main_part_id().clone();
        let len16 = u32::try_from(para_text(&session, p0).encode_utf16().count()).unwrap();
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: part,
                        paragraph_id: p0,
                        utf16_offset: len16,
                    },
                )
                .unwrap(),
            )
            .unwrap();
        for mut_cmd in ["edit.cut", "edit.paste", "doc.replace", "doc.replaceAll"] {
            assert_eq!(
                session.can_execute(&cmd(mut_cmd)).reason_key,
                Some(expected_reason)
            );
        }
        assert!(session.can_execute(&cmd("edit.copy")).enabled);
        assert!(session.can_execute(&cmd("doc.find")).enabled);
        assert!(session.can_execute(&cmd("doc.wordCount")).enabled);
        assert!(exec(&mut session, "edit.copy", json!({})).is_ok());
        assert!(exec(&mut session, "doc.find", json!({ "query": "a" })).is_ok());
        assert!(exec(&mut session, "doc.wordCount", json!({})).is_ok());
    }

    #[test]
    fn clipboard_and_search_commands_honor_tracking_readonly_and_locked_sdt() {
        let mut tracked = build_session_with_body_xml(
            "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
            "<w:trackRevisions/>",
        );
        assert!(tracked.can_execute(&cmd("edit.paste")).enabled);
        assert!(tracked.can_execute(&cmd("doc.replace")).enabled);
        assert!(tracked.can_execute(&cmd("doc.replaceAll")).enabled);
        assert_eq!(
            tracked.can_execute(&cmd("table.insert")).reason_key,
            Some("disabledReason.trackedOnly")
        );
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let err_png = exec(&mut tracked, "edit.paste", json!({ "pngBase64": png_b64 }))
            .expect_err("image paste must reject under trackRevisions");
        assert_eq!(
            err_png.disabled_reason_key(),
            Some("disabledReason.trackedOnly")
        );

        let ro = build_session_with_body_xml(
            "<w:p><w:r><w:t>ReadOnly</w:t></w:r></w:p>",
            "<w:documentProtection w:edit=\"readOnly\" w:enforcement=\"1\"/>",
        );
        assert_protected_clipboard_search(ro, "disabledReason.viewing");

        let locked = build_session_with_body_xml(
            "<w:sdt><w:sdtPr><w:lock w:val=\"contentLocked\"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>",
            "",
        );
        assert_protected_clipboard_search(locked, "disabledReason.contentLocked");
    }

    #[test]
    fn image_position_and_resize_with_position_commit_atomically() {
        let mut session = build_session_with_body_xml("<w:p><w:r><w:t>Hello</w:t></w:r></w:p>", "");
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let img = exec(
            &mut session,
            "image.insert",
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400,
                "anchor": {
                    "mode": "square",
                    "relativeFromH": "page",
                    "offsetXEmu": 914_400,
                    "relativeFromV": "page",
                    "offsetYEmu": 914_400
                }
            }),
        )
        .unwrap();
        let drawing_id = img.data["drawingId"].as_u64().unwrap();
        exec(
            &mut session,
            "image.position",
            json!({
                "drawingId": drawing_id,
                "relativeFromH": "page",
                "offsetXEmu": 1_828_800,
                "relativeFromV": "page",
                "offsetYEmu": 2_743_200
            }),
        )
        .unwrap();
        let layout_after_pos = session.ensure_layout().unwrap();
        let d_after_pos = layout_after_pos.pages[0]
            .floating_anchors
            .iter()
            .find(|d| d.node_id.0 == drawing_id)
            .expect("floating drawing laid out");
        assert!((d_after_pos.rect.x0 - 144.0).abs() < 0.5);
        assert!((d_after_pos.rect.y0 - 216.0).abs() < 0.5);

        exec(
            &mut session,
            "image.resize",
            json!({
                "drawingId": drawing_id,
                "widthEmu": 2_743_200,
                "heightEmu": 1_828_800,
                "position": {
                    "relativeFromH": "page",
                    "offsetXEmu": 457_200,
                    "relativeFromV": "page",
                    "offsetYEmu": 914_400
                }
            }),
        )
        .unwrap();
        let layout_after_resize = session.ensure_layout().unwrap();
        let d_after_resize = layout_after_resize.pages[0]
            .floating_anchors
            .iter()
            .find(|d| d.node_id.0 == drawing_id)
            .unwrap();
        assert!((d_after_resize.rect.x0 - 36.0).abs() < 0.5);
        assert!((d_after_resize.rect.y0 - 72.0).abs() < 0.5);
        assert!((d_after_resize.rect.width() - 216.0).abs() < 0.5);
        assert!((d_after_resize.rect.height() - 144.0).abs() < 0.5);

        // Single undo reverts both resize and position atomically.
        exec(&mut session, "edit.undo", json!({})).unwrap();
        let layout_reverted = session.ensure_layout().unwrap();
        let d_reverted = layout_reverted.pages[0]
            .floating_anchors
            .iter()
            .find(|d| d.node_id.0 == drawing_id)
            .unwrap();
        assert!((d_reverted.rect.x0 - 144.0).abs() < 0.5);
        assert!((d_reverted.rect.y0 - 216.0).abs() < 0.5);
        assert!((d_reverted.rect.width() - 72.0).abs() < 0.5);
        assert!((d_reverted.rect.height() - 72.0).abs() < 0.5);
    }

    #[test]
    fn ime_and_image_position_enforce_readonly_tracked_and_locked_sdt() {
        let mut tracked = build_session_with_body_xml(
            "<w:p><w:r><w:t>Hello</w:t></w:r></w:p>",
            "<w:trackRevisions/>",
        );
        assert!(tracked.can_execute(&cmd("ime.start")).enabled);
        exec(&mut tracked, "ime.start", json!({})).unwrap();
        exec(
            &mut tracked,
            "ime.update",
            json!({ "text": "に", "cursorUtf16": 1 }),
        )
        .unwrap();
        assert!(tracked.ime().is_active());
        exec(&mut tracked, "ime.commit", json!({ "text": "日" })).unwrap();
        assert!(!tracked.ime().is_active());
        let p0 = tracked.store().body().index().paragraphs()[0];
        let para =
            rocx_store::ops::find_element_in_part(tracked.package().main_part(), p0).unwrap();
        assert_eq!(rocx_store::project_final_paragraph_text(para), "日Hello");
        let inv = rocx_review::RevisionInventory::scan(tracked.package()).unwrap();
        assert!(
            inv.groups
                .iter()
                .any(|g| g.primary_kind == rocx_contracts::RevisionKind::Insertion)
        );
        exec(&mut tracked, "edit.undo", json!({})).unwrap();
        let para_undone =
            rocx_store::ops::find_element_in_part(tracked.package().main_part(), p0).unwrap();
        assert_eq!(
            rocx_store::project_final_paragraph_text(para_undone),
            "Hello"
        );
        assert_eq!(
            exec(
                &mut tracked,
                "image.position",
                json!({ "drawingId": 1, "relativeFromH": "page", "offsetXEmu": 0 })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::Rejected
        );

        let mut ro = build_session_with_body_xml(
            "<w:p><w:r><w:t>ReadOnly</w:t></w:r></w:p>",
            "<w:documentProtection w:edit=\"readOnly\" w:enforcement=\"1\"/>",
        );
        assert_eq!(
            ro.can_execute(&cmd("ime.start")).reason_key,
            Some("disabledReason.viewing")
        );
        assert_eq!(
            exec(&mut ro, "ime.start", json!({}))
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::Rejected
        );
        assert!(!ro.ime().is_active());
        assert_eq!(
            exec(
                &mut ro,
                "image.position",
                json!({ "drawingId": 1, "relativeFromH": "page", "offsetXEmu": 0 })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::Rejected
        );

        let mut locked = build_session_with_body_xml(
            "<w:sdt><w:sdtPr><w:lock w:val=\"contentLocked\"/></w:sdtPr><w:sdtContent><w:p><w:r><w:t>Locked</w:t></w:r></w:p></w:sdtContent></w:sdt>",
            "",
        );
        assert_eq!(
            locked.can_execute(&cmd("ime.start")).reason_key,
            Some("disabledReason.contentLocked")
        );
        assert_eq!(
            exec(&mut locked, "ime.start", json!({}))
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::Rejected
        );
        assert!(!locked.ime().is_active());
        assert_eq!(
            exec(&mut locked, "edit.insertText", json!({ "text": "" }))
                .unwrap_err()
                .control_error_code(),
            ControlErrorCode::Rejected
        );

        // Drawing inside a contentLocked SDT cannot be positioned even with explicit drawingId.
        let mut sdt_img = build_session_with_body_xml("<w:p><w:r><w:t>X</w:t></w:r></w:p>", "");
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        let img = exec(
            &mut sdt_img,
            "image.insert",
            json!({
                "bytesBase64": png_b64,
                "contentType": "image/png",
                "widthEmu": 914_400,
                "heightEmu": 914_400,
                "anchor": {
                    "mode": "square",
                    "relativeFromH": "page",
                    "offsetXEmu": 914_400,
                    "relativeFromV": "page",
                    "offsetYEmu": 914_400
                }
            }),
        )
        .unwrap();
        let _ = img.data["drawingId"].as_u64().unwrap();
        exec(&mut sdt_img, "edit.selectAll", json!({})).unwrap();
        exec(
            &mut sdt_img,
            "insert.contentControl",
            json!({ "kind": "richText", "inline": true, "lock": "contentLocked" }),
        )
        .unwrap();
        fn first_drawing_in_elem(
            elem: &rocx_store::OoxmlElement,
        ) -> Option<rocx_contracts::NodeId> {
            if elem.kind == rocx_store::NodeKind::Drawing {
                return Some(elem.id);
            }
            for child in &elem.children {
                if let Some(ce) = child.as_element()
                    && let Some(found) = first_drawing_in_elem(ce)
                {
                    return Some(found);
                }
            }
            None
        }
        let locked_drawing_id = first_drawing_in_elem(
            &super::story_part(sdt_img.package(), &StoryScope::Body)
                .expect("body part")
                .root,
        )
        .expect("drawing inside locked SDT");
        assert_eq!(
            exec(
                &mut sdt_img,
                "image.position",
                json!({ "drawingId": locked_drawing_id.0, "relativeFromH": "page", "offsetXEmu": 0 })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::Rejected
        );
    }

    #[test]
    fn zoom_bounds_allow_20_to_600_and_fit_commands_compute_clamped_factors() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        session.set_zoom(0.20).unwrap();
        assert!((session.zoom() - 0.20).abs() < 1e-9);
        session.set_zoom(6.0).unwrap();
        assert!((session.zoom() - 6.0).abs() < 1e-9);

        let clamped_low = exec(&mut session, "view.set_zoom", json!({ "zoom": 0.05 })).unwrap();
        assert!((clamped_low.snapshot.zoom - 0.20).abs() < 1e-9);
        let clamped_high = exec(&mut session, "view.set_zoom", json!({ "zoom": 9.0 })).unwrap();
        assert!((clamped_high.snapshot.zoom - 6.0).abs() < 1e-9);

        let layout = session.ensure_layout().unwrap();
        let page = &layout.pages[0];
        let content_w = page.content_rect.width().max(72.0);
        let expected_fit_width = (1000.0 / (page.width_pt + 32.0)).clamp(0.20, 6.0);
        let expected_fit_page = ((1000.0 / (page.width_pt + 32.0))
            .min(800.0 / (page.height_pt + 32.0)))
        .clamp(0.20, 6.0);
        let expected_optimal = ((1000.0 - 32.0) / content_w).clamp(0.20, 6.0);

        let fw = exec(
            &mut session,
            "view.zoom_fit_width",
            json!({ "viewportWidthPt": 1000.0 }),
        )
        .unwrap();
        assert!((fw.data["zoom"].as_f64().unwrap() - expected_fit_width).abs() < 1e-6);
        assert!((session.zoom() - expected_fit_width).abs() < 1e-6);

        let fp = exec(
            &mut session,
            "view.zoom_fit_page",
            json!({ "viewportWidthPt": 1000.0, "viewportHeightPt": 800.0 }),
        )
        .unwrap();
        assert!((fp.data["zoom"].as_f64().unwrap() - expected_fit_page).abs() < 1e-6);
        assert!((session.zoom() - expected_fit_page).abs() < 1e-6);

        let opt = exec(
            &mut session,
            "view.zoom_optimal",
            json!({ "viewportWidthPt": 1000.0 }),
        )
        .unwrap();
        assert!((opt.data["zoom"].as_f64().unwrap() - expected_optimal).abs() < 1e-6);
        assert!((session.zoom() - expected_optimal).abs() < 1e-6);

        // Extreme viewport bounds clamp cleanly to 0.20..=6.0.
        let tiny = exec(
            &mut session,
            "view.zoom_fit_width",
            json!({ "viewportWidthPt": 40.0 }),
        )
        .unwrap();
        assert!((tiny.data["zoom"].as_f64().unwrap() - 0.20).abs() < 1e-9);
        let huge = exec(
            &mut session,
            "view.zoom_optimal",
            json!({ "viewportWidthPt": 10_000.0 }),
        )
        .unwrap();
        assert!((huge.data["zoom"].as_f64().unwrap() - 6.0).abs() < 1e-9);

        // Reject zero/negative/missing viewport sizes cleanly.
        for bad_cmd in [
            "view.zoom_fit_width",
            "view.zoom_fit_page",
            "view.zoom_optimal",
        ] {
            assert_eq!(
                exec(&mut session, bad_cmd, json!({}))
                    .unwrap_err()
                    .control_error_code(),
                ControlErrorCode::BadRequest
            );
            assert_eq!(
                exec(
                    &mut session,
                    bad_cmd,
                    json!({ "viewportWidthPt": 0.0, "viewportHeightPt": 800.0 })
                )
                .unwrap_err()
                .control_error_code(),
                ControlErrorCode::BadRequest
            );
            assert_eq!(
                exec(
                    &mut session,
                    bad_cmd,
                    json!({ "viewportWidthPt": -100.0, "viewportHeightPt": 800.0 })
                )
                .unwrap_err()
                .control_error_code(),
                ControlErrorCode::BadRequest
            );
        }
        assert_eq!(
            exec(
                &mut session,
                "view.zoom_fit_page",
                json!({ "viewportWidthPt": 1000.0, "viewportHeightPt": 0.0 })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::BadRequest
        );
    }

    #[test]
    fn page_layout_and_picture_watermark_commands_validate_bounds() {
        let dir = TempDirGuard::new("page_layout_bounds");
        let valid_png = dir.path().join("wm.png");
        let tiny_png: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x04, 0x00, 0x00,
            0x00, 0xB5, 0x1C, 0x0C, 0x02, 0x00, 0x00, 0x00, 0x0B, 0x49, 0x44, 0x41, 0x54, 0x78,
            0xDA, 0x63, 0x64, 0x60, 0x00, 0x00, 0x00, 0x06, 0x00, 0x02, 0x30, 0x81, 0xD0, 0x2F,
            0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        std::fs::write(&valid_png, tiny_png).unwrap();
        let bad_txt = dir.path().join("not_an_image.txt");
        std::fs::write(&bad_txt, b"plain text").unwrap();

        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        exec(
            &mut session,
            "edit.insertText",
            json!({ "text": "OneTwoThree" }),
        )
        .unwrap();

        // Valid extended page setup, columns, even/odd breaks, page borders, page color, and picture watermark.
        exec(
            &mut session,
            "section.pageSetupExtended",
            json!({
                "gutterTwips": 720,
                "rtlGutter": true,
                "mirrorMargins": true,
                "verticalAlign": "center",
            }),
        )
        .unwrap();
        exec(
            &mut session,
            "section.columns",
            json!({ "count": 3, "spaceTwips": 360, "equalWidth": true, "separator": true }),
        )
        .unwrap();
        exec(&mut session, "section.evenPageBreak", json!({})).unwrap();
        exec(&mut session, "section.oddPageBreak", json!({})).unwrap();
        exec(
            &mut session,
            "section.pageBorders",
            json!({
                "offsetFrom": "page",
                "display": "allPages",
                "zOrder": "front",
                "edges": [
                    { "edge": "top", "val": "single", "sizeEighthsPt": 12, "spacePt": 24, "color": "112233" },
                    { "edge": "bottom", "val": "single", "sizeEighthsPt": 12, "spacePt": 24, "color": "112233" }
                ]
            }),
        )
        .unwrap();
        exec(
            &mut session,
            "design.pageColor",
            json!({ "color": "#DDEBF7" }),
        )
        .unwrap();
        exec(
            &mut session,
            "insert.watermark",
            json!({
                "spec": "picture",
                "path": valid_png.to_string_lossy(),
                "washout": true,
                "scalePct": 150
            }),
        )
        .unwrap();
        exec(
            &mut session,
            "design.pageColor",
            json!({ "color": "clear" }),
        )
        .unwrap();

        // Bounds rejections:
        for bad_color in ["ZZZZZZ", "#123", "", "red"] {
            assert_eq!(
                exec(
                    &mut session,
                    "design.pageColor",
                    json!({ "color": bad_color })
                )
                .unwrap_err()
                .control_error_code(),
                ControlErrorCode::BadRequest
            );
            assert_eq!(
                exec(
                    &mut session,
                    "section.pageBorders",
                    json!({
                        "edges": [{ "edge": "top", "val": "single", "color": bad_color }]
                    })
                )
                .unwrap_err()
                .control_error_code(),
                ControlErrorCode::BadRequest
            );
        }
        for bad_count in [0, 46] {
            assert_eq!(
                exec(
                    &mut session,
                    "section.columns",
                    json!({ "count": bad_count })
                )
                .unwrap_err()
                .control_error_code(),
                ControlErrorCode::BadRequest
            );
        }
        assert_eq!(
            exec(
                &mut session,
                "section.pageSetupExtended",
                json!({ "gutterTwips": -10 })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::BadRequest
        );
        assert_eq!(
            exec(
                &mut session,
                "section.pageSetupExtended",
                json!({ "gutterPt": -2.0 })
            )
            .unwrap_err()
            .control_error_code(),
            ControlErrorCode::BadRequest
        );
        assert!(
            exec(
                &mut session,
                "insert.watermark",
                json!({ "spec": "picture", "path": dir.path().join("missing.png").to_string_lossy() })
            )
            .is_err()
        );
        assert!(
            exec(
                &mut session,
                "insert.watermark",
                json!({ "spec": "picture", "path": bad_txt.to_string_lossy() })
            )
            .is_err()
        );
    }

    fn m15_assert_shell_view_commands(session: &mut EditorSession) {
        assert_eq!(session.ui_scale().factor(), 1.0);
        let scale_out = exec(session, "view.setUiScale", json!({ "scale": 1.25 })).unwrap();
        assert!(scale_out.changed);
        assert_eq!(session.ui_scale().factor(), 1.25);
        assert_eq!(scale_out.snapshot.ui_scale.factor(), 1.25);
        for bad_scale in [json!({ "scale": 0.5 }), json!({ "scale": 3.0 }), json!({})] {
            assert_eq!(
                exec(session, "view.setUiScale", bad_scale)
                    .unwrap_err()
                    .control_error_code(),
                ControlErrorCode::BadRequest
            );
        }

        assert!(!session.show_style_spotlight());
        let spot_out = exec(session, "view.toggleStyleSpotlight", json!({})).unwrap();
        assert!(spot_out.changed);
        assert!(session.show_style_spotlight());
        assert!(spot_out.snapshot.show_style_spotlight);

        assert!(!session.ribbon_collapsed());
        let rib_out = exec(session, "view.toggleRibbonCollapsed", json!({})).unwrap();
        assert!(rib_out.changed);
        assert!(session.ribbon_collapsed());
        assert!(rib_out.snapshot.ribbon_collapsed);
    }

    fn m15_assert_core_properties_commands(session: &mut EditorSession) {
        let initial_props = exec(session, "doc.getProperties", json!({})).unwrap();
        assert!(!initial_props.changed);
        assert!(initial_props.data["core"]["title"].is_null());

        let set_props = exec(
            session,
            "doc.setProperties",
            json!({
                "title": "Design Spec",
                "creator": "Ada Lovelace",
                "keywords": "rust, ooxml"
            }),
        )
        .unwrap();
        assert!(set_props.changed);
        assert_eq!(set_props.data["core"]["title"], "Design Spec");
        assert_eq!(set_props.data["core"]["creator"], "Ada Lovelace");

        let read_back = exec(session, "doc.getProperties", json!({})).unwrap();
        assert_eq!(read_back.data["core"]["title"], "Design Spec");
        assert_eq!(read_back.data["core"]["keywords"], "rust, ooxml");

        for bad in [
            json!({ "title": "Bad\u{0000}Title" }),
            json!({ "description": "x".repeat(4097) }),
            json!({}),
        ] {
            assert!(exec(session, "doc.setProperties", bad).is_err());
        }

        exec(session, "edit.undo", json!({})).unwrap();
        let after_undo_props = exec(session, "doc.getProperties", json!({})).unwrap();
        assert!(after_undo_props.data["core"]["title"].is_null());
        exec(session, "edit.redo", json!({})).unwrap();
        let after_redo_props = exec(session, "doc.getProperties", json!({})).unwrap();
        assert_eq!(after_redo_props.data["core"]["title"], "Design Spec");
    }

    fn m15_assert_symbol_and_doc_language(session: &mut EditorSession) {
        exec(session, "edit.insertText", json!({ "text": "Alpha" })).unwrap();
        exec(session, "edit.splitParagraph", json!({})).unwrap();
        exec(session, "edit.insertText", json!({ "text": "Beta" })).unwrap();

        let sym_out = exec(session, "insert.symbol", json!({ "symbol": "§" })).unwrap();
        assert!(sym_out.changed);
        let text_with_sym = exec(session, "doc.getText", json!({})).unwrap();
        assert!(
            text_with_sym.data["text"]
                .as_str()
                .unwrap()
                .contains("Beta§")
        );
        assert!(exec(session, "insert.symbol", json!({ "symbol": "\u{0000}" })).is_err());

        exec(session, "edit.undo", json!({})).unwrap();
        let text_no_sym = exec(session, "doc.getText", json!({})).unwrap();
        assert!(!text_no_sym.data["text"].as_str().unwrap().contains('§'));
        exec(session, "edit.redo", json!({})).unwrap();

        let lang_out = exec(
            session,
            "proof.setRunLanguage",
            json!({ "lang": "fr-FR", "scope": "document" }),
        )
        .unwrap();
        assert!(lang_out.changed);
        assert_eq!(lang_out.data["paragraphsUpdated"], 2);
        let xml_fr = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert_eq!(xml_fr.matches(r#"w:val="fr-FR""#).count(), 2);
        exec(session, "edit.undo", json!({})).unwrap();
        let xml_undone = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert!(!xml_undone.contains("fr-FR"));
        exec(session, "edit.redo", json!({})).unwrap();
        let xml_redone = String::from_utf8(
            rocx_store::serialize_ooxml_part(session.package().main_part()).unwrap(),
        )
        .unwrap();
        assert_eq!(xml_redone.matches(r#"w:val="fr-FR""#).count(), 2);
    }

    fn m15_assert_objects_goto_and_readonly(session: &mut EditorSession) {
        exec(session, "insert.bookmark", json!({ "name": "TargetMark" })).unwrap();
        exec(
            session,
            "table.insert",
            json!({ "rows": 2, "cols": 2, "insertAfter": true }),
        )
        .unwrap();
        let png_b64 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
        let img_out = exec(
            session,
            "image.insert",
            json!({ "bytesBase64": png_b64, "contentType": "image/png", "name": "DecoImg", "altText": "Spacer" }),
        )
        .unwrap();
        let drawing_id = rocx_contracts::NodeId(img_out.data["drawingId"].as_u64().unwrap());
        exec(
            session,
            "image.altText",
            json!({ "drawingId": drawing_id.0, "decorative": true }),
        )
        .unwrap();

        let objs = exec(session, "doc.listObjects", json!({})).unwrap();
        assert!(!objs.changed);
        assert_eq!(objs.data["counts"]["tables"], 1);
        assert_eq!(objs.data["counts"]["images"], 1);
        assert_eq!(objs.data["counts"]["bookmarks"], 1);
        assert_eq!(objs.data["images"][0]["decorative"], true);

        let p0 = session.store().body().index().paragraphs()[0];
        let goto_bm = exec(
            session,
            "nav.goTo",
            json!({ "kind": "bookmark", "value": "TargetMark" }),
        )
        .unwrap();
        assert!(!goto_bm.changed);
        let goto_p1 = exec(session, "nav.goTo", json!({ "kind": "page", "value": 1 })).unwrap();
        assert_eq!(goto_p1.data["paragraphId"], p0.0);
        assert!(exec(session, "nav.goTo", json!({ "kind": "page", "value": 999 })).is_err());

        exec(
            session,
            "review.setDocumentProtection",
            json!({ "edit": "readOnly", "enforced": true }),
        )
        .unwrap();
        for (id, payload) in [
            ("doc.setProperties", json!({ "title": "Blocked" })),
            ("insert.symbol", json!({ "symbol": "©" })),
            (
                "proof.setRunLanguage",
                json!({ "lang": "de-DE", "scope": "document" }),
            ),
            (
                "image.altText",
                json!({ "drawingId": drawing_id.0, "decorative": false }),
            ),
        ] {
            let err =
                exec(session, id, payload).expect_err("ReadOnly protection must reject mutation");
            assert_eq!(err.control_error_code(), ControlErrorCode::Rejected);
        }
    }

    #[test]
    fn m15_shell_properties_objects_goto_symbol_and_whole_doc_language_commands() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        m15_assert_shell_view_commands(&mut session);
        m15_assert_core_properties_commands(&mut session);
        m15_assert_symbol_and_doc_language(&mut session);
        m15_assert_objects_goto_and_readonly(&mut session);
    }

    #[test]
    fn multilevel_and_chapter_numbering_commands_dispatch_and_list_styles() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "Item 1" })).unwrap();
        exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "Item 2" })).unwrap();
        exec(&mut session, "edit.splitParagraph", json!({})).unwrap();
        exec(&mut session, "edit.insertText", json!({ "text": "Item 3" })).unwrap();

        let p0 = session.store().body().index().paragraphs()[0];
        let p2 = session.store().body().index().paragraphs()[2];
        let part_id = session.package().main_part_id().clone();
        session
            .set_selection(
                DocumentSelection::new(
                    StoryScope::Body,
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p0,
                        utf16_offset: 0,
                    },
                    CaretPosition {
                        part_id: part_id.clone(),
                        paragraph_id: p2,
                        utf16_offset: 0,
                    },
                )
                .unwrap(),
            )
            .unwrap();

        let ml = exec(
            &mut session,
            "list.multilevel",
            json!({
                "preset": "decimalOutline",
                "styleId": "OutlineStyle",
                "name": "Outline Style",
                "applyToSelection": true
            }),
        )
        .unwrap();
        assert!(ml.changed);
        assert!(ml.data["numId"].as_str().is_some());

        // Move caret to p2 and restart / set value / continue.
        session
            .set_selection(DocumentSelection::collapsed(
                StoryScope::Body,
                CaretPosition {
                    part_id: part_id.clone(),
                    paragraph_id: p2,
                    utf16_offset: 0,
                },
            ))
            .unwrap();
        let set_val = exec(
            &mut session,
            "list.setNumberingValue",
            json!({ "startAt": 7, "restart": true }),
        )
        .unwrap();
        assert!(set_val.changed);

        let cont = exec(&mut session, "list.continueNumbering", json!({})).unwrap();
        assert!(cont.changed);

        let restart = exec(&mut session, "list.restartNumbering", json!({})).unwrap();
        assert!(restart.changed);

        // Chapter numbering links Heading1..Heading9.
        let ch = exec(
            &mut session,
            "list.chapterNumbering",
            json!({ "preset": "chapterPrefix" }),
        )
        .unwrap();
        assert!(ch.changed);

        let styles = exec(&mut session, "list.listStyles", json!({})).unwrap();
        assert!(!styles.changed);
        let defs = styles.data["definitions"]
            .as_array()
            .expect("definitions array");
        assert!(defs.len() >= 2);
        assert!(
            styles.data["listStyles"]
                .as_array()
                .expect("listStyles array")
                .iter()
                .any(|s| s["styleId"] == "OutlineStyle")
        );

        let registry = CommandRegistry::default_builtin();
        let list_meta = registry.meta("list.listStyles").unwrap();
        assert!(!crate::control::is_non_idempotent_command(
            "list.listStyles",
            list_meta
        ));
    }

    #[test]
    fn issue1_content_lock_early_exit_and_session_query_cache_invalidation() {
        let mut session = EditorSession::new_blank(SessionConfig::default()).unwrap();
        let para_id = session.store().body().index().paragraphs()[0];
        assert!(super::check_selection_editable(&session).is_none());
        assert!(!super::is_node_content_locked(
            &session.package().main_part().root,
            para_id,
            false
        ));

        // Populate revision-keyed caches on initial revision.
        assert!(!session.cached_has_comments());
        assert!(!session.cached_has_any_picture_drawing());
        assert!(
            session
                .cached_revision_inventory()
                .unwrap()
                .groups
                .is_empty()
        );
        assert!(session.story_has_any_paragraph(&StoryScope::Body));

        // Add a comment and verify cache invalidates immediately on revision bump.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("comment.create").unwrap(),
                serde_json::json!({ "text": "Review note" }),
            ))
            .unwrap();
        assert!(session.cached_has_comments());

        // Add a locked SDT around text and verify indexed lock check catches it.
        session
            .execute_command(CommandRequest::new(
                CommandId::new("insert.contentControl").unwrap(),
                serde_json::json!({
                    "kind": "plainText",
                    "tag": "locked-tag",
                    "lock": "contentLocked"
                }),
            ))
            .unwrap();
        let sdts = rocx_store::list_document_content_controls(session.package());
        assert_eq!(sdts.len(), 1);
        assert!(super::is_node_content_locked(
            &session.package().main_part().root,
            sdts[0].sdt_id,
            false
        ));
    }
}
