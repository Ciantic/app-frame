//! In-house validation traits, derive macros, structured errors, and built-in rules.

pub mod core;
pub mod rules;

pub use appframe_macros::Validate;
pub use appframe_macros::ValidateFields;
pub use core::FallbackValidate;
pub use core::HasValidate;
pub use core::Validate;
pub use core::ValidateFields;
pub use core::ValidateProbe;
pub use core::ValidationContext;
pub use core::ValidationError;
pub use core::ValidationErrors;
pub use regex::Regex;
