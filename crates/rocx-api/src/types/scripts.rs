use super::{CommandId, ControlErrorCode, Deserialize, RevisionId, Serialize, Value};

/// Parsed and validated JSON batch command script (`version == 1`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScriptFile {
    /// Script schema version (must equal [`crate::SCRIPT_SCHEMA_VERSION`]).
    pub version: u32,
    /// Optional human-readable description of the batch script.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Ordered command steps executed sequentially (`1..=MAX_SCRIPT_STEPS`).
    pub steps: Vec<ScriptStep>,
}

/// Single command step within a [`ScriptFile`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScriptStep {
    /// Optional caller-supplied step label echoed in [`ScriptStepResult`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Canonical dot-delimited command identifier (for example `edit.insertText`).
    pub command: CommandId,
    /// JSON parameter object or `null` passed to `command` (nesting depth `<= 32`).
    #[serde(default)]
    pub params: Value,
}

/// Execution options controlling [`crate::run_script`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScriptRunOptions {
    /// Stops on the first failed or dry-run-blocked step and marks remaining steps
    /// [`ScriptStepStatus::Skipped`] when `true` (`true` by default).
    pub stop_on_error: bool,
    /// Evaluates command availability via `can_execute` without mutating the document when `true`
    /// (`false` by default).
    pub dry_run: bool,
    /// Optional prefix used to construct monotonic control `request_id` tokens
    /// (`<prefix>-step-<idx>`) on non-idempotent steps.
    ///
    /// [`ScriptRunOptions::default()`] eagerly generates one unique `request_id_prefix` per
    /// struct instance. Callers reusing one `ScriptRunOptions` across multiple live
    /// [`crate::run_script`] invocations on the same `ControlServer` should set
    /// `request_id_prefix: None` (so a fresh prefix is generated each call) or construct a fresh
    /// `ScriptRunOptions::default()` per run, unless intentionally testing replay deduplication.
    pub request_id_prefix: Option<String>,
}

impl Default for ScriptRunOptions {
    fn default() -> Self {
        Self {
            stop_on_error: true,
            dry_run: false,
            request_id_prefix: Some(crate::script::next_script_run_prefix()),
        }
    }
}

/// Per-step execution or dry-run status reported inside [`ScriptStepResult`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ScriptStepStatus {
    /// Command executed cleanly against the document backend.
    Executed,
    /// Dry-run availability check succeeded (`enabled == true`); zero mutations performed.
    DryRunAllowed,
    /// Dry-run availability check reported the command disabled (`enabled == false`).
    DryRunBlocked,
    /// Step failed due to unknown command, invalid parameters, rejection, or transport failure.
    Failed,
    /// Step was skipped because an earlier step failed/blocked while `stop_on_error` was `true`.
    Skipped,
}

/// Per-step execution or dry-run record included in [`ScriptRunReport`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptStepResult {
    /// Zero-based index of this step in [`ScriptFile::steps`].
    pub step_index: usize,
    /// Optional correlation identifier copied from [`ScriptStep::id`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Command identifier executed or validated for this step.
    pub command: CommandId,
    /// Outcome status for this step.
    pub status: ScriptStepStatus,
    /// Monotonic control `request_id` attached to non-idempotent live steps
    /// (`<prefix>-step-<idx>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// Package revision after execution when [`ScriptStepStatus::Executed`], otherwise `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<RevisionId>,
    /// `true` when an executed command committed a document mutation.
    #[serde(default)]
    pub changed: bool,
    /// Command-specific JSON result payload when [`ScriptStepStatus::Executed`], otherwise `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
    /// Stable [`ControlErrorCode`] when failed or dry-run-blocked, otherwise `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<ControlErrorCode>,
    /// Human-readable error or disabled reason when failed or dry-run-blocked, otherwise `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Optional `rocx-i18n` disabled-reason key when command gating blocked execution.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason_key: Option<String>,
}

/// Aggregate execution summary returned by [`crate::run_script`].
///
/// Always satisfies `succeeded + failed + skipped == total_steps`. In live runs (`dry_run == false`),
/// `executed == succeeded + failed`; in dry-run validation (`dry_run == true`), `executed == 0`,
/// `succeeded` counts [`ScriptStepStatus::DryRunAllowed`], and `failed` counts
/// [`ScriptStepStatus::DryRunBlocked`] plus [`ScriptStepStatus::Failed`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptRunReport {
    /// Total number of steps in [`ScriptFile::steps`].
    pub total_steps: usize,
    /// Number of steps dispatched via command execution (`0` when `dry_run == true`).
    pub executed: usize,
    /// Number of steps that succeeded (`Executed` in live mode; `DryRunAllowed` in dry-run mode).
    pub succeeded: usize,
    /// Number of steps that failed or were blocked (`Failed` in live mode; `DryRunBlocked` plus
    /// `Failed` in dry-run mode).
    pub failed: usize,
    /// Number of trailing steps skipped after an error under `stop_on_error: true`.
    pub skipped: usize,
    /// `true` when executed in non-mutating dry-run mode.
    pub dry_run: bool,
    /// Ordered per-step outcomes matching [`ScriptFile::steps`].
    pub results: Vec<ScriptStepResult>,
}
