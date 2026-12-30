//! Transport-agnostic API errors.

use crate::validation::ValidationErrors;
use std::error::Error as StdError;
use std::fmt;

pub type ApiResult<T> = Result<T, ApiError>;

/// Everything a handler or middleware can reject with.
#[derive(Debug)]
pub enum ApiError {
    BadRequest {
        detail: String,
    },
    Unauthorized,
    Forbidden,
    UniqueViolation,
    ForeignKeyViolation,
    VersionConflict,
    CheckViolation,
    NotNullViolation,
    NotFound,
    Conflict {
        detail: String,
    },
    Unprocessable {
        detail: String,
    },
    Validation {
        errors: ValidationErrors,
    },
    Internal {
        source: Box<dyn StdError + Send + Sync>,
    },
}

impl ApiError {
    pub fn bad_request(detail: impl Into<String>) -> Self {
        Self::BadRequest {
            detail: detail.into(),
        }
    }

    pub fn conflict(detail: impl Into<String>) -> Self {
        Self::Conflict {
            detail: detail.into(),
        }
    }

    pub fn unprocessable(detail: impl Into<String>) -> Self {
        Self::Unprocessable {
            detail: detail.into(),
        }
    }

    pub fn validation(errors: ValidationErrors) -> Self {
        Self::Validation { errors }
    }

    pub fn internal(source: impl StdError + Send + Sync + 'static) -> Self {
        Self::Internal {
            source: Box::new(source),
        }
    }
}

impl fmt::Display for ApiError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadRequest { detail }
            | Self::Conflict { detail }
            | Self::Unprocessable { detail } => formatter.write_str(detail),
            Self::Validation { errors } => errors.fmt(formatter),
            Self::Unauthorized => formatter.write_str("unauthorized"),
            Self::Forbidden => {
                formatter.write_str("You do not have permission to perform this operation.")
            }
            Self::UniqueViolation => {
                formatter.write_str("A record with the same value already exists.")
            }
            Self::ForeignKeyViolation => {
                formatter.write_str("The operation violates a reference between records.")
            }
            Self::VersionConflict => {
                formatter.write_str("The record has been modified since it was retrieved.")
            }
            Self::CheckViolation => formatter.write_str("A value violates a data constraint."),
            Self::NotNullViolation => formatter.write_str("A required value is missing."),
            Self::NotFound => formatter.write_str("not found"),
            Self::Internal { source } => source.fmt(formatter),
        }
    }
}

impl StdError for ApiError {
    fn source(&self) -> Option<&(dyn StdError + 'static)> {
        match self {
            Self::Internal { source } => Some(&**source),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for ApiError {
    fn from(error: serde_json::Error) -> Self {
        Self::bad_request(error.to_string())
    }
}

impl From<ValidationErrors> for ApiError {
    fn from(errors: ValidationErrors) -> Self {
        Self::validation(errors)
    }
}
