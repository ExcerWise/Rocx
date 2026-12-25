//! Shared configuration and compact DTO types for `rocx-api`.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rocx_commands::PathSandbox;
use rocx_contracts::{
    AuthorIdentity, CommandId, ControlErrorCode, ImportWarning, MarkupFilter, MarkupViewMode,
    MergeConflictPolicy, NodeId, PartId, ResourceLimits, RevisionChangeId, RevisionId,
    RevisionKind,
};
use rocx_i18n::Locale;
use rocx_io::{FormatId, MarkdownExportOptions, TemplateOpenMode};
use rocx_sandbox::RetryTier;
use rocx_store::StoryScope;
use rocx_versioning::{VersionKind, VersionStore};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub use rocx_commands::{FindMatch, ReplaceReport, WordCountStats};
pub use rocx_contracts::{
    ComplianceConfig, ComplianceDomain, CompliancePackInfo, ComplianceRuleSummary,
    DictionaryPackInfo, DictionaryPackSource, FidelityDiagnosticEntry, FidelityDiagnosticKind,
    FidelityDiagnostics, HyphenationAcrossPageRule, HyphenationSettings, LanguageToolConfig,
    PrivacyAuditReport, PrivacyScrubOptions, PrivacyScrubReport, ProofRuleConfig, RedactionMark,
    RedactionPdfOptions, RedactionStyle, RedactionTarget, ThesaurusEntry, ThesaurusSense,
    WordCountMethod, WordSpacingControl,
};
pub use rocx_io::ExportLossReport;
pub use rocx_store::StyleKind;

const fn default_true() -> bool {
    true
}

pub(crate) mod camel_merge_conflict_policy {
    use rocx_contracts::MergeConflictPolicy;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    pub(crate) fn serialize<S>(
        policy: &MergeConflictPolicy,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(policy.as_id_str())
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<MergeConflictPolicy, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        MergeConflictPolicy::from_id_str(&raw)
            .ok_or_else(|| D::Error::custom(format!("unsupported conflictPolicy `{raw}`")))
    }
}

pub(crate) const fn markup_mode_str(mode: MarkupViewMode) -> &'static str {
    match mode {
        MarkupViewMode::AllMarkup => "allMarkup",
        MarkupViewMode::SimpleMarkup => "simpleMarkup",
        MarkupViewMode::NoMarkup => "noMarkup",
        MarkupViewMode::Original => "original",
    }
}

pub(crate) mod camel_markup_mode {
    use rocx_contracts::MarkupViewMode;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    use super::markup_mode_str;

    pub(crate) fn serialize<S>(mode: &MarkupViewMode, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(markup_mode_str(*mode))
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<MarkupViewMode, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        match raw.as_str() {
            "allMarkup" | "AllMarkup" => Ok(MarkupViewMode::AllMarkup),
            "simpleMarkup" | "SimpleMarkup" => Ok(MarkupViewMode::SimpleMarkup),
            "noMarkup" | "NoMarkup" => Ok(MarkupViewMode::NoMarkup),
            "original" | "Original" => Ok(MarkupViewMode::Original),
            other => Err(D::Error::custom(format!(
                "unsupported markupMode `{other}`"
            ))),
        }
    }
}

pub(crate) mod camel_revision_kind {
    use rocx_contracts::RevisionKind;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    const fn as_camel(kind: RevisionKind) -> &'static str {
        match kind {
            RevisionKind::Insertion => "insertion",
            RevisionKind::Deletion => "deletion",
            RevisionKind::MoveFrom => "moveFrom",
            RevisionKind::MoveTo => "moveTo",
            RevisionKind::FormatChange => "formatChange",
            RevisionKind::ParagraphMarkInsert => "paragraphMarkInsert",
            RevisionKind::ParagraphMarkDelete => "paragraphMarkDelete",
            RevisionKind::TableRowInsert => "tableRowInsert",
            RevisionKind::TableRowDelete => "tableRowDelete",
            RevisionKind::TableCellMerge => "tableCellMerge",
            RevisionKind::TableCellInsert => "tableCellInsert",
            RevisionKind::TableCellDelete => "tableCellDelete",
            RevisionKind::NumberingChange => "numberingChange",
            RevisionKind::CustomXmlInsert => "customXmlInsert",
            RevisionKind::CustomXmlDelete => "customXmlDelete",
            RevisionKind::CustomXmlMoveFrom => "customXmlMoveFrom",
            RevisionKind::CustomXmlMoveTo => "customXmlMoveTo",
        }
    }

    pub(crate) fn serialize<S>(kind: &RevisionKind, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(as_camel(*kind))
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<RevisionKind, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        match raw.as_str() {
            "insertion" | "Insertion" => Ok(RevisionKind::Insertion),
            "deletion" | "Deletion" => Ok(RevisionKind::Deletion),
            "moveFrom" | "MoveFrom" => Ok(RevisionKind::MoveFrom),
            "moveTo" | "MoveTo" => Ok(RevisionKind::MoveTo),
            "formatChange" | "FormatChange" => Ok(RevisionKind::FormatChange),
            "paragraphMarkInsert" | "ParagraphMarkInsert" => Ok(RevisionKind::ParagraphMarkInsert),
            "paragraphMarkDelete" | "ParagraphMarkDelete" => Ok(RevisionKind::ParagraphMarkDelete),
            "tableRowInsert" | "TableRowInsert" => Ok(RevisionKind::TableRowInsert),
            "tableRowDelete" | "TableRowDelete" => Ok(RevisionKind::TableRowDelete),
            "tableCellMerge" | "TableCellMerge" => Ok(RevisionKind::TableCellMerge),
            "tableCellInsert" | "TableCellInsert" => Ok(RevisionKind::TableCellInsert),
            "tableCellDelete" | "TableCellDelete" => Ok(RevisionKind::TableCellDelete),
            "numberingChange" | "NumberingChange" => Ok(RevisionKind::NumberingChange),
            "customXmlInsert" | "CustomXmlInsert" => Ok(RevisionKind::CustomXmlInsert),
            "customXmlDelete" | "CustomXmlDelete" => Ok(RevisionKind::CustomXmlDelete),
            "customXmlMoveFrom" | "CustomXmlMoveFrom" => Ok(RevisionKind::CustomXmlMoveFrom),
            "customXmlMoveTo" | "CustomXmlMoveTo" => Ok(RevisionKind::CustomXmlMoveTo),
            other => Err(D::Error::custom(format!(
                "unsupported revision kind `{other}`"
            ))),
        }
    }
}

pub(crate) mod camel_version_kind {
    use rocx_versioning::VersionKind;
    use serde::{Deserialize, Deserializer, Serializer, de::Error as _};

    const fn as_camel(kind: VersionKind) -> &'static str {
        match kind {
            VersionKind::AutoSave => "autoSave",
            VersionKind::Named => "named",
            VersionKind::PreRestore => "preRestore",
        }
    }

    pub(crate) fn serialize<S>(kind: &VersionKind, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(as_camel(*kind))
    }

    pub(crate) fn deserialize<'de, D>(deserializer: D) -> Result<VersionKind, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        match raw.as_str() {
            "autoSave" | "AutoSave" => Ok(VersionKind::AutoSave),
            "named" | "Named" => Ok(VersionKind::Named),
            "preRestore" | "PreRestore" => Ok(VersionKind::PreRestore),
            other => Err(D::Error::custom(format!(
                "unsupported version kind `{other}`"
            ))),
        }
    }
}

mod connection;
pub use self::connection::{ApiConfig, BackendKind, CommandInfo, ConnectOptions, SelectionInfo};

mod conversion;
pub use self::conversion::{ConvertFormat, ConvertOptions, ConvertReport};

mod queries;
pub use self::queries::{
    DocumentText, OutlineEntry, OutlineResult, ParagraphInfo, ParagraphPage, ParagraphQueryOptions,
    RunInfo, TableCellInfo, TableInfo, TablePage, TableQueryOptions, TextQueryOptions,
};

mod editing;
pub use self::editing::{
    DocumentSummary, FindParams, FindResult, ParagraphAlign, ReplaceParams, SetSelectionParams,
    StyleEntry,
};

mod proofing;
pub use self::proofing::{
    ComplianceCheckReport, ComplianceConfigInfo, ComplianceIssue, ComplianceSummary,
    GrammarConfigInfo, ProofCategory, ProofIssue, ProofRuleInfo, ProofSeverity,
};

mod persistence;
pub use self::persistence::{ExportReport, SaveReport};

mod revisions;
pub use self::revisions::{
    ChangeAtomInfo, ChangeGroupInfo, ChangeInventoryResult, ChangeResolutionResult,
    CommentEntryInfo, CommentThreadInfo,
};

mod comparison;
pub use self::comparison::{
    CompareDocumentsParams, CompareOptions, CompareResult, MergeDocumentsParams, MergeResult,
};

mod versions;
pub use self::versions::{
    RestoreAsCopyResult, VersionEntryInfo, VersionListResult, VersionRestoreResult,
};

mod scripts;
pub use self::scripts::{
    ScriptFile, ScriptRunOptions, ScriptRunReport, ScriptStep, ScriptStepResult, ScriptStepStatus,
};

mod redaction;
pub use self::redaction::{ApplyRedactionsResult, RedactionPageRect};

mod printing;
pub use self::printing::{PrintJobPlanParams, PrintJobPlanResult, PrintTrayInfo, PrinterInfo};

mod mail_merge;
pub use self::mail_merge::{
    MailMergeDataSourceInput, MailMergeExecuteParams, MailMergeExecuteResult,
    MailMergeFieldInsertParams, MailMergeOutputMode, MailMergePreviewInfo, MailMergeStateInfo,
};

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommandListEnvelope {
    pub commands: Vec<CommandInfo>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct StyleListEnvelope {
    pub styles: Vec<StyleEntry>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ProofCheckEnvelope {
    pub spans: Vec<ProofIssue>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct DictionaryListEnvelope {
    pub packs: Vec<DictionaryPackInfo>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ThesaurusLookupEnvelope {
    pub entry: Option<ThesaurusEntry>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CompliancePackListEnvelope {
    pub packs: Vec<CompliancePackInfo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CommentThreadListEnvelope {
    pub threads: Vec<CommentThreadInfo>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CreateCommentEnvelope {
    pub comment_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SaveVersionEnvelope {
    pub version: VersionEntryInfo,
}

#[cfg(test)]
mod tests;
