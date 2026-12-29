//! Transport-agnostic API error type and dbkit/sqlx mappings.

use crate::validation::ValidationErrors;
use sqlx::Error as SqlxError;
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
            Self::Forbidden => formatter.write_str("forbidden"),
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

impl From<SqlxError> for ApiError {
    fn from(error: SqlxError) -> Self {
        match &error {
            SqlxError::Database(database) => match database.kind() {
                sqlx::error::ErrorKind::UniqueViolation => {
                    Self::conflict("a unique constraint rejected the write")
                }
                sqlx::error::ErrorKind::ForeignKeyViolation => {
                    Self::conflict("a foreign key constraint rejected the write")
                }
                sqlx::error::ErrorKind::NotNullViolation => {
                    Self::unprocessable("a not-null constraint rejected the write")
                }
                sqlx::error::ErrorKind::CheckViolation => {
                    Self::unprocessable("a check constraint rejected the write")
                }
                _ => Self::internal(error),
            },
            _ => Self::internal(error),
        }
    }
}
