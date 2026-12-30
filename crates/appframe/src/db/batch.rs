//! Shared helpers for set-based batch mutations: codec binding and database error mapping.

use crate::db::codec::DbArguments;
use crate::db::codec::DbCodec;
use serde::Serialize;
use sqlx::error::ErrorKind;

/// Per-column presence across a batch of rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColPresence {
    AllAbsent,
    AllPresent,
    Mixed,
}

/// Canonical JSON key string for duplicate detection and `RETURNING` order restoration.
pub fn key_string<K: Serialize>(key: &K) -> String {
    serde_json::to_string(key).expect("primary key serializes to JSON")
}

/// Binds a single scalar value and records its JSON representation.
pub fn bind_single_value<T>(
    value: &T,
    arguments: &mut DbArguments,
    values: &mut Vec<serde_json::Value>,
) -> Result<(), sqlx::Error>
where
    T: DbCodec + Serialize,
{
    value.bind_db(arguments)?;
    values.push(serde_json::to_value(value).unwrap_or(serde_json::Value::Null));
    Ok(())
}

/// Mutation failures classified from `sqlx::Error` across PostgreSQL and SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbConstraintError {
    UniqueViolation(String),
    ForeignKeyViolation(String),
    CheckViolation(String),
    NotNullViolation(String),
    PermissionDenied(String),
}

pub fn classify_db_error(error: &sqlx::Error) -> Option<DbConstraintError> {
    let db = error.as_database_error()?;
    let classify = match db.kind() {
        ErrorKind::UniqueViolation => DbConstraintError::UniqueViolation,
        ErrorKind::ForeignKeyViolation => DbConstraintError::ForeignKeyViolation,
        ErrorKind::CheckViolation => DbConstraintError::CheckViolation,
        ErrorKind::NotNullViolation => DbConstraintError::NotNullViolation,
        _ if db.code().as_deref() == Some("42501") => DbConstraintError::PermissionDenied,
        _ => return None,
    };
    Some(classify(db.message().to_owned()))
}

macro_rules! impl_mutation_error {
    ($error:ty) => {
        impl From<sqlx::Error> for $error {
            fn from(error: sqlx::Error) -> Self {
                use $crate::db::batch::DbConstraintError::*;
                match $crate::db::batch::classify_db_error(&error) {
                    Some(UniqueViolation(detail)) => Self::Conflict { detail },
                    Some(ForeignKeyViolation(detail)) => Self::ForeignKeyViolation { detail },
                    Some(CheckViolation(detail)) => Self::CheckViolation { detail },
                    Some(NotNullViolation(detail)) => Self::NotNullViolation { detail },
                    Some(PermissionDenied(detail)) => Self::PermissionDenied { detail },
                    None => Self::Sqlx(error),
                }
            }
        }
    };
}

pub(crate) use impl_mutation_error;
