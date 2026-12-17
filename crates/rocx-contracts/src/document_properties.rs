use super::{
    Deserialize, EngineError, MAX_CUSTOM_PROP_NAME_BYTES, Serialize, is_valid_iso_date_prefix,
    is_valid_xml10_char, sanitize_core_prop_field, validate_core_prop_field,
};

/// OPC Dublin Core & package core properties stored in `docProps/core.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DocumentCoreProperties {
    /// `<dc:title>`
    pub title: Option<String>,
    /// `<dc:subject>`
    pub subject: Option<String>,
    /// `<dc:creator>`
    pub creator: Option<String>,
    /// `<cp:keywords>`
    pub keywords: Option<String>,
    /// `<dc:description>`
    pub description: Option<String>,
    /// `<cp:category>`
    pub category: Option<String>,
    /// `<cp:lastModifiedBy>`
    pub last_modified_by: Option<String>,
    /// `<dcterms:created>` (W3CDTF timestamp string)
    pub created: Option<String>,
    /// `<dcterms:modified>` (W3CDTF timestamp string)
    pub modified: Option<String>,
}

impl DocumentCoreProperties {
    /// Validates every populated field against `MAX_CORE_PROP_BYTES` and XML 1.0 safety.
    pub fn validate(&self) -> Result<(), EngineError> {
        for (name, val) in [
            ("title", self.title.as_deref()),
            ("subject", self.subject.as_deref()),
            ("creator", self.creator.as_deref()),
            ("keywords", self.keywords.as_deref()),
            ("description", self.description.as_deref()),
            ("category", self.category.as_deref()),
            ("lastModifiedBy", self.last_modified_by.as_deref()),
            ("created", self.created.as_deref()),
            ("modified", self.modified.as_deref()),
        ] {
            validate_core_prop_field(name, val)?;
        }
        Ok(())
    }

    /// Returns a copy with XML-invalid characters stripped and fields truncated to `<= MAX_CORE_PROP_BYTES`.
    #[must_use]
    pub fn sanitized(self) -> Self {
        Self {
            title: sanitize_core_prop_field(self.title),
            subject: sanitize_core_prop_field(self.subject),
            creator: sanitize_core_prop_field(self.creator),
            keywords: sanitize_core_prop_field(self.keywords),
            description: sanitize_core_prop_field(self.description),
            category: sanitize_core_prop_field(self.category),
            last_modified_by: sanitize_core_prop_field(self.last_modified_by),
            created: sanitize_core_prop_field(self.created),
            modified: sanitize_core_prop_field(self.modified),
        }
    }
}

/// Value type stored in an OOXML `docProps/custom.xml` property (`vt:*`).
#[repr(u8)]
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum CustomPropertyType {
    /// Text string (`<vt:lpwstr>`).
    #[default]
    Text = 0,
    /// Numeric value (`<vt:r8>` / `<vt:i4>`).
    Number = 1,
    /// ISO-8601 / W3CDTF timestamp (`<vt:filetime>`).
    Date = 2,
    /// Boolean value (`<vt:bool>`).
    Boolean = 3,
}

/// Single custom document property entry stored in `docProps/custom.xml`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentCustomProperty {
    /// Property name (`property/@name`).
    pub name: String,
    /// Value variant (`vt:*`).
    pub prop_type: CustomPropertyType,
    /// Serialized property value text.
    pub value: String,
}

impl DocumentCustomProperty {
    /// Validates property name, length bounds, XML 1.0 safety, and typed value syntax.
    pub fn validate(&self) -> Result<(), EngineError> {
        let trimmed_name = self.name.trim();
        if trimmed_name.is_empty() {
            return Err(EngineError::InvalidIdentifier(
                "custom property name must not be empty".to_owned(),
            ));
        }
        if self.name.len() > MAX_CUSTOM_PROP_NAME_BYTES {
            return Err(EngineError::ResourceLimitExceeded(format!(
                "custom property name `{trimmed_name}` exceeds {MAX_CUSTOM_PROP_NAME_BYTES} bytes"
            )));
        }
        if !self.name.chars().all(is_valid_xml10_char) {
            return Err(EngineError::InvalidIdentifier(
                "custom property name contains invalid XML 1.0 characters".to_owned(),
            ));
        }
        if matches!(
            trimmed_name.to_ascii_lowercase().as_str(),
            "__proto__" | "constructor" | "prototype"
        ) {
            return Err(EngineError::InvalidIdentifier(format!(
                "reserved custom property name `{trimmed_name}`"
            )));
        }
        validate_core_prop_field(trimmed_name, Some(&self.value))?;
        let trimmed_val = self.value.trim();
        match self.prop_type {
            CustomPropertyType::Text => Ok(()),
            CustomPropertyType::Number => {
                if trimmed_val.parse::<f64>().is_ok_and(f64::is_finite) {
                    Ok(())
                } else {
                    Err(EngineError::InvalidIdentifier(format!(
                        "custom property `{trimmed_name}` must be a finite number"
                    )))
                }
            }
            CustomPropertyType::Boolean => {
                if matches!(
                    trimmed_val.to_ascii_lowercase().as_str(),
                    "true" | "false" | "1" | "0"
                ) {
                    Ok(())
                } else {
                    Err(EngineError::InvalidIdentifier(format!(
                        "custom property `{trimmed_name}` must be true or false"
                    )))
                }
            }
            CustomPropertyType::Date => {
                if is_valid_iso_date_prefix(trimmed_val) {
                    Ok(())
                } else {
                    Err(EngineError::InvalidIdentifier(format!(
                        "custom property `{trimmed_name}` must be a YYYY-MM-DD date/timestamp"
                    )))
                }
            }
        }
    }
}
