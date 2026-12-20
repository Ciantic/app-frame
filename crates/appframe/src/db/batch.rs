//! Shared helpers for set-based batch mutations: codec binding and constraint error mapping.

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

/// Constraint violations classified from `sqlx::Error` across PostgreSQL and SQLite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DbConstraintError {
    UniqueViolation(String),
    ForeignKeyViolation(String),
}

/// Classifies unique and foreign-key constraint errors via `sqlx::error::DatabaseError::kind()`.
pub fn classify_db_error(error: &sqlx::Error) -> Option<DbConstraintError> {
    let sqlx::Error::Database(db) = error else {
        return None;
    };
    match db.kind() {
        ErrorKind::UniqueViolation => {
            Some(DbConstraintError::UniqueViolation(db.message().to_owned()))
        }
        ErrorKind::ForeignKeyViolation => Some(DbConstraintError::ForeignKeyViolation(
            db.message().to_owned(),
        )),
        _ => None,
    }
}
