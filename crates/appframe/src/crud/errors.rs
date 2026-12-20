//! Conversions from database errors into [`ApiError`].

use crate::api::ApiError;
use crate::db::DeleteError;
use crate::db::InsertError;
use crate::db::MergeError;
use crate::db::PatchError;
use crate::db::query;

impl From<query::Error> for ApiError {
    fn from(error: query::Error) -> Self {
        Self::bad_request(error.to_string())
    }
}

impl From<InsertError> for ApiError {
    fn from(error: InsertError) -> Self {
        match error {
            InsertError::EmptyBatch | InsertError::BatchTooLarge { .. } => {
                Self::bad_request(error.to_string())
            }
            InsertError::Conflict { .. } | InsertError::ForeignKeyViolation { .. } => {
                Self::conflict(error.to_string())
            }
            InsertError::NotInserted { .. } => Self::conflict("an insert returned no primary key"),
            InsertError::NotATable | InsertError::SqlError(_) => Self::internal(error),
            InsertError::Sqlx(error) => Self::from(error),
        }
    }
}

impl From<PatchError> for ApiError {
    fn from(error: PatchError) -> Self {
        match error {
            PatchError::EmptyBatch
            | PatchError::BatchTooLarge { .. }
            | PatchError::DuplicateKey { .. }
            | PatchError::EmptyPatch { .. }
            | PatchError::NullForNonNullable { .. } => Self::bad_request(error.to_string()),
            PatchError::NotFound { .. } => Self::NotFound,
            PatchError::VersionConflict { .. }
            | PatchError::Conflict { .. }
            | PatchError::ForeignKeyViolation { .. } => Self::conflict(error.to_string()),
            PatchError::KeyColumns { .. }
            | PatchError::VersionColumns
            | PatchError::NotATable
            | PatchError::SqlError(_) => Self::internal(error),
            PatchError::Sqlx(error) => Self::from(error),
        }
    }
}

impl From<MergeError> for ApiError {
    fn from(error: MergeError) -> Self {
        match error {
            MergeError::EmptyBatch
            | MergeError::BatchTooLarge { .. }
            | MergeError::DuplicateKey { .. }
            | MergeError::NullForNonNullable { .. } => Self::bad_request(error.to_string()),
            MergeError::NotFound { .. } => Self::NotFound,
            MergeError::VersionConflict { .. }
            | MergeError::Conflict { .. }
            | MergeError::ForeignKeyViolation { .. } => Self::conflict(error.to_string()),
            MergeError::NotATable | MergeError::SqlError(_) => Self::internal(error),
            MergeError::Sqlx(error) => Self::from(error),
        }
    }
}

impl From<DeleteError> for ApiError {
    fn from(error: DeleteError) -> Self {
        match error {
            DeleteError::EmptyBatch
            | DeleteError::BatchTooLarge { .. }
            | DeleteError::DuplicateKey { .. } => Self::bad_request(error.to_string()),
            DeleteError::NotFound { .. } => Self::NotFound,
            DeleteError::VersionConflict { .. } | DeleteError::ForeignKeyViolation { .. } => {
                Self::conflict(error.to_string())
            }
            DeleteError::KeyColumns { .. }
            | DeleteError::VersionColumns
            | DeleteError::NotATable
            | DeleteError::SqlError(_) => Self::internal(error),
            DeleteError::Sqlx(error) => Self::from(error),
        }
    }
}
