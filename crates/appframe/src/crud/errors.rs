//! Conversions from database errors into [`ApiError`].

use crate::api::ApiError;
use crate::db::DeleteError;
use crate::db::InsertError;
use crate::db::MergeError;
use crate::db::PatchError;
use crate::db::batch::DbConstraintError;
use crate::db::batch::classify_db_error;
use crate::db::query;

impl From<query::Error> for ApiError {
    fn from(error: query::Error) -> Self {
        match error {
            query::Error::Encode(error @ sqlx::Error::Database(_)) => Self::from(error),
            _ => Self::bad_request(error.to_string()),
        }
    }
}

impl From<InsertError> for ApiError {
    fn from(error: InsertError) -> Self {
        match error {
            InsertError::EmptyBatch | InsertError::BatchTooLarge { .. } => {
                Self::bad_request(error.to_string())
            }
            InsertError::Conflict { .. } => Self::UniqueViolation,
            InsertError::ForeignKeyViolation { .. } => Self::ForeignKeyViolation,
            InsertError::NotInserted { .. } => Self::conflict("an insert returned no primary key"),
            InsertError::NotATable | InsertError::SqlError(_) => Self::internal(error),
            InsertError::PermissionDenied { .. } => Self::Forbidden,
            InsertError::CheckViolation { .. } => Self::CheckViolation,
            InsertError::NotNullViolation { .. } => Self::NotNullViolation,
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
            PatchError::VersionConflict { .. } => Self::VersionConflict,
            PatchError::Conflict { .. } => Self::UniqueViolation,
            PatchError::ForeignKeyViolation { .. } => Self::ForeignKeyViolation,
            PatchError::KeyColumns { .. }
            | PatchError::VersionColumns
            | PatchError::NotATable
            | PatchError::SqlError(_) => Self::internal(error),
            PatchError::PermissionDenied { .. } => Self::Forbidden,
            PatchError::CheckViolation { .. } => Self::CheckViolation,
            PatchError::NotNullViolation { .. } => Self::NotNullViolation,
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
            MergeError::VersionConflict { .. } => Self::VersionConflict,
            MergeError::Conflict { .. } => Self::UniqueViolation,
            MergeError::ForeignKeyViolation { .. } => Self::ForeignKeyViolation,
            MergeError::NotATable | MergeError::SqlError(_) => Self::internal(error),
            MergeError::PermissionDenied { .. } => Self::Forbidden,
            MergeError::CheckViolation { .. } => Self::CheckViolation,
            MergeError::NotNullViolation { .. } => Self::NotNullViolation,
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
            DeleteError::VersionConflict { .. } => Self::VersionConflict,
            DeleteError::Conflict { .. } => Self::UniqueViolation,
            DeleteError::ForeignKeyViolation { .. } => Self::ForeignKeyViolation,
            DeleteError::KeyColumns { .. }
            | DeleteError::VersionColumns
            | DeleteError::NotATable
            | DeleteError::SqlError(_) => Self::internal(error),
            DeleteError::PermissionDenied { .. } => Self::Forbidden,
            DeleteError::CheckViolation { .. } => Self::CheckViolation,
            DeleteError::NotNullViolation { .. } => Self::NotNullViolation,
            DeleteError::Sqlx(error) => Self::from(error),
        }
    }
}

impl From<sqlx::Error> for ApiError {
    fn from(error: sqlx::Error) -> Self {
        match classify_db_error(&error) {
            Some(DbConstraintError::PermissionDenied(_)) => Self::Forbidden,
            Some(DbConstraintError::UniqueViolation(_)) => Self::UniqueViolation,
            Some(DbConstraintError::ForeignKeyViolation(_)) => Self::ForeignKeyViolation,
            Some(DbConstraintError::CheckViolation(_)) => Self::CheckViolation,
            Some(DbConstraintError::NotNullViolation(_)) => Self::NotNullViolation,
            None => Self::internal(error),
        }
    }
}
