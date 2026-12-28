pub use rocx_fidelity_core::schema::{
    SchemaCheckResult, ValidatorJsonReport, ValidatorSession, validate_schema_pair_cached,
};

#[cfg(test)]
pub use rocx_fidelity_core::schema::{
    SchemaErrorEntry, SchemaSignatureCount, diff_schema_errors, diff_validator_reports,
    validate_odt_bytes, validate_odt_container, validate_schema_pair,
};
