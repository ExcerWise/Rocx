#![forbid(unsafe_code)]

//! Shared external-oracle, visual comparison, schema validation, and telemetry primitives
//! used by both the DOCX (`xtask fidelity`) and standalone PDF (`rocx-pdf-fidelity`) harnesses.

pub mod engines;
pub mod schema;
pub mod telemetry;
pub mod visual;
