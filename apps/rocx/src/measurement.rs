#![forbid(unsafe_code)]

//! Unit-aware measurement formatting, bounded arithmetic expression evaluation,
//! and OS system-locale default unit resolution.

pub use rocx_app_core::measurement::{
    LengthUnit, MeasurementError, MeasurementSystem, StepModifier, eval_angle_deg,
    eval_integer_usize, eval_length_pt, eval_percent, eval_scalar, format_angle_deg,
    format_length, format_num_trim, format_percent, split_measurement_list,
};
