#![forbid(unsafe_code)]
#![warn(missing_docs)]

//! Layer 5 synchronous programmatic API over `Rocx` headless sessions and live desktop windows.
//!
//! [`DocxClient`] exposes one unified command, query, and snapshot surface across both in-process
//! [`rocx_commands::EditorSession`] instances and authenticated `127.0.0.1` loopback TCP control
//! connections to running desktop `rocx` windows.

pub mod backend;
pub mod client;
pub mod convert;
pub mod editing;
pub mod error;
pub mod mail_merge;
pub mod query;
pub mod review;
pub mod script;
pub mod types;
pub mod zotero;

pub use backend::{default_profile_dir, resolve_connect_key};
pub use client::DocxClient;
pub use convert::{
    ConvertRuntime, convert_bytes, convert_bytes_with_registry, convert_file,
    convert_file_with_registry,
};
pub use error::ApiError;
pub use rocx_commands::{
    CommandError, CommandMeta, CommandOutcome, CommandRegistry, CommandRequest, ControlClient,
    EditorSession, MAX_COMMAND_PARAMS_DEPTH, MAX_REQUEST_ID_BYTES, PathSandbox,
    RemoteCanExecuteState, SessionSnapshot, builtin_registry, is_non_idempotent_command,
    validate_json_depth, validate_loopback_languagetool_endpoint,
};
pub use rocx_contracts::{
    AuthorIdentity, CommandId, ControlErrorCode, ImportWarning, ImportWarningKind, MarkupFilter,
    MarkupViewMode, MergeConflictPolicy, NodeId, PageSize, PartId, PrivacyAuditReport,
    PrivacyScrubOptions, PrivacyScrubReport, RedactionMark, RedactionPdfOptions, RedactionStyle,
    RedactionTarget, ResourceLimits, RevisionChangeId, RevisionId, RevisionKind, SecretCredential,
    ZoteroBibOptions, ZoteroCitationCluster, ZoteroCitationItem, ZoteroCollectionSummary,
    ZoteroConfig, ZoteroConnectionMode, ZoteroConnectionState, ZoteroConnectionStatus,
    ZoteroDocumentCitationInfo, ZoteroDocumentPrefs, ZoteroGroupSummary, ZoteroItemSummary,
    ZoteroLocatorLabel, ZoteroNoteType, ZoteroStyledParagraph, ZoteroStyledRun,
};
pub use rocx_control_key::ControlKeyError;
pub use rocx_fonts::FontRegistry;
pub use rocx_i18n::Locale;
pub use rocx_io::{
    ExportLossReport, FormatId, FormatRegistry, MarkdownExportOptions, TemplateOpenMode,
};
pub use rocx_sandbox::{RetryTier, SandboxError, SandboxFailureKind, SandboxPolicy};
pub use rocx_store::{
    MailMergeDataSourceKind, MailMergeDataType, MailMergeDestination, MailMergeFieldMapData,
    MailMergeMainDocType, MailMergeOdso, MailMergeSettings, NoteKind, OoxmlPackage, StoryScope,
};
pub use rocx_versioning::{VersionKind, VersionStore};
pub use script::{
    MAX_SCRIPT_BYTES, MAX_SCRIPT_STEPS, SCRIPT_SCHEMA_VERSION, load_script_file, parse_script_json,
    run_script,
};
pub use types::{
    ApiConfig, ApplyRedactionsResult, BackendKind, ChangeAtomInfo, ChangeGroupInfo,
    ChangeInventoryResult, ChangeResolutionResult, CommandInfo, CommentEntryInfo,
    CommentThreadInfo, CompareDocumentsParams, CompareOptions, CompareResult,
    ComplianceCheckReport, ComplianceConfig, ComplianceConfigInfo, ComplianceDomain,
    ComplianceIssue, CompliancePackInfo, ComplianceRuleSummary, ComplianceSummary, ConnectOptions,
    ConvertFormat, ConvertOptions, ConvertReport, DictionaryPackInfo, DictionaryPackSource,
    DocumentSummary, DocumentText, ExportReport, FindMatch, FindParams, FindResult,
    GrammarConfigInfo, HyphenationAcrossPageRule, HyphenationSettings, LanguageToolConfig,
    MailMergeDataSourceInput, MailMergeExecuteParams, MailMergeExecuteResult,
    MailMergeFieldInsertParams, MailMergeOutputMode, MailMergePreviewInfo, MailMergeStateInfo,
    MergeDocumentsParams, MergeResult, OutlineEntry, OutlineResult, ParagraphAlign, ParagraphInfo,
    ParagraphPage, ParagraphQueryOptions, PrintJobPlanParams, PrintJobPlanResult, PrintTrayInfo,
    PrinterInfo, ProofCategory, ProofIssue, ProofRuleConfig, ProofRuleInfo, ProofSeverity,
    RedactionPageRect, ReplaceParams, ReplaceReport, RestoreAsCopyResult, RunInfo, SaveReport,
    ScriptFile, ScriptRunOptions, ScriptRunReport, ScriptStep, ScriptStepResult, ScriptStepStatus,
    SelectionInfo, SetSelectionParams, StyleEntry, StyleKind, TableCellInfo, TableInfo, TablePage,
    TableQueryOptions, TextQueryOptions, ThesaurusEntry, ThesaurusSense, VersionEntryInfo,
    VersionListResult, VersionRestoreResult, WordCountMethod, WordCountStats, WordSpacingControl,
};
pub use zotero::ZoteroDocumentSummary;
