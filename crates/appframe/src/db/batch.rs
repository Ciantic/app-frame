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

/// Whether a PostgreSQL column type is an array type (e.g. `text[]`).
pub fn is_array_pg_type(pg_type: &str) -> bool {
    pg_type.trim().ends_with("[]")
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

/// Binds a column of optional scalar references as a single PostgreSQL array parameter.
pub fn bind_column_scalar<'a, T>(
    values: impl Iterator<Item = Option<&'a T>>,
    arguments: &mut DbArguments,
) -> Result<(), sqlx::Error>
where
    T: DbCodec + 'a,
{
    T::bind_pg_column(values, arguments)
}

/// Binds a column of optional vectors as `text[]` of PostgreSQL array literals for `unnest(...)::<pg_type>`.
pub fn bind_column_pg_array<'a, E>(
    values: impl Iterator<Item = Option<&'a Vec<E>>>,
    arguments: &mut DbArguments,
) -> Result<(), sqlx::Error>
where
    E: Serialize + 'a,
{
    match arguments {
        #[cfg(feature = "postgres")]
        DbArguments::Pg(pg) => {
            use sqlx::Arguments as _;
            let col: Vec<Option<String>> = values
                .map(|opt| opt.map(|elems| crate::db::postgres::codec::to_pg_array_literal(elems)))
                .collect();
            pg.add(col).map_err(sqlx::Error::Encode)
        }
        #[cfg(feature = "sqlite")]
        DbArguments::Sqlite(_) => {
            let _ = values;
            Err(sqlx::Error::Protocol(
                "column-array binding is only supported on PostgreSQL".into(),
            ))
        }
    }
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
