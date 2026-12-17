use std::fmt;

use serde::{Deserialize, Serialize};

use crate::errors::EngineError;

/// Stable node identifier within a `TreeDocumentStore` tree.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct NodeId(pub u64);

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// Monotonically increasing document revision identifier.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct RevisionId(pub u64);

impl fmt::Display for RevisionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

fn validate_non_empty_token(kind: &str, value: &str) -> Result<(), EngineError> {
    if value.is_empty() {
        return Err(EngineError::InvalidIdentifier(format!(
            "{kind} cannot be empty"
        )));
    }
    if value.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(EngineError::InvalidIdentifier(format!(
            "{kind} cannot contain whitespace or control characters"
        )));
    }
    Ok(())
}

/// Validated OPC package part path (e.g. `word/document.xml`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct PartId(String);

impl PartId {
    /// Validates and constructs an OPC `PartId`.
    ///
    /// Rejects empty strings, whitespace/control characters, leading slashes,
    /// backslashes, empty path segments, and `.` or `..` traversal segments.
    pub fn new(raw: impl Into<String>) -> Result<Self, EngineError> {
        let value = raw.into();
        validate_non_empty_token("PartId", &value)?;
        if value.starts_with('/') {
            return Err(EngineError::InvalidIdentifier(format!(
                "PartId cannot have a leading `/`: {value}"
            )));
        }
        if value.contains('\\') {
            return Err(EngineError::InvalidIdentifier(format!(
                "PartId cannot contain `\\`: {value}"
            )));
        }
        if value
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
        {
            return Err(EngineError::InvalidIdentifier(format!(
                "PartId contains empty or traversal segment: {value}"
            )));
        }
        Ok(Self(value))
    }

    /// Returns the validated part path string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for PartId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for PartId {
    type Error = EngineError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// Validated unified command identifier (e.g. `text.bold`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct CommandId(String);

impl CommandId {
    /// Validates and constructs a `CommandId`, rejecting empty, whitespace, or control-char inputs.
    pub fn new(raw: impl Into<String>) -> Result<Self, EngineError> {
        let value = raw.into();
        validate_non_empty_token("CommandId", &value)?;
        Ok(Self(value))
    }

    /// Returns the validated command identifier string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CommandId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for CommandId {
    type Error = EngineError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// Validated UI chrome control slot identifier (e.g. `font.family`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String")]
pub struct SlotId(String);

impl SlotId {
    /// Validates and constructs a `SlotId`, rejecting empty, whitespace, or control-char inputs.
    pub fn new(raw: impl Into<String>) -> Result<Self, EngineError> {
        let value = raw.into();
        validate_non_empty_token("SlotId", &value)?;
        Ok(Self(value))
    }

    /// Returns the validated slot identifier string.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SlotId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for SlotId {
    type Error = EngineError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

#[cfg(test)]
mod tests;
