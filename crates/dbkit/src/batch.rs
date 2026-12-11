//! Shared helpers for set-based batch mutations: column-array binding and PG error mapping.

use serde::Serialize;
use sqlx::Arguments;
use sqlx::Encode;
use sqlx::Postgres;
use sqlx::Type;
use sqlx::postgres::PgArguments;
use sqlx::postgres::PgHasArrayType;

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
pub fn bind_single_value<'q, T>(
    value: &'q T,
    arguments: &mut PgArguments,
    values: &mut Vec<serde_json::Value>,
) -> Result<(), sqlx::Error>
where
    T: Type<Postgres> + Encode<'q, Postgres> + Serialize,
{
    arguments.add(value).map_err(sqlx::Error::Encode)?;
    values.push(serde_json::to_value(value).unwrap_or(serde_json::Value::Null));
    Ok(())
}

/// Binds a column of optional scalar references as a single PostgreSQL array parameter.
pub fn bind_column_scalar<'a, T>(
    values: impl Iterator<Item = Option<&'a T>>,
    arguments: &mut PgArguments,
) -> Result<(), sqlx::Error>
where
    T: Type<Postgres> + PgHasArrayType + for<'q> Encode<'q, Postgres> + Sync + 'a,
{
    let col: Vec<Option<&'a T>> = values.collect();
    arguments.add(col).map_err(sqlx::Error::Encode)
}

/// Binds a column of optional vectors as `text[]` of PostgreSQL array literals for `unnest(...)::<pg_type>`.
pub fn bind_column_pg_array<'a, E>(
    values: impl Iterator<Item = Option<&'a Vec<E>>>,
    arguments: &mut PgArguments,
) -> Result<(), sqlx::Error>
where
    E: Serialize + 'a,
{
    let col: Vec<Option<String>> = values
        .map(|opt| opt.map(|elems| to_pg_array_literal(elems)))
        .collect();
    arguments.add(col).map_err(sqlx::Error::Encode)
}

fn to_pg_array_literal<E: Serialize>(elems: &[E]) -> String {
    let mut out = String::from("{");
    for (idx, elem) in elems.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        match serde_json::to_value(elem).unwrap_or(serde_json::Value::Null) {
            serde_json::Value::Null => out.push_str("NULL"),
            serde_json::Value::Bool(b) => out.push_str(if b { "true" } else { "false" }),
            serde_json::Value::Number(n) => out.push_str(&n.to_string()),
            serde_json::Value::String(s) => push_pg_array_quoted(&mut out, &s),
            other => push_pg_array_quoted(&mut out, &other.to_string()),
        }
    }
    out.push('}');
    out
}

fn push_pg_array_quoted(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(ch),
        }
    }
    out.push('"');
}

/// PostgreSQL constraint violations classified from `sqlx::Error`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PgConstraintError {
    UniqueViolation(String),
    ForeignKeyViolation(String),
}

/// Classifies PostgreSQL SQLSTATE `23505` (unique) and `23503` (foreign key) errors.
pub fn classify_pg_error(error: &sqlx::Error) -> Option<PgConstraintError> {
    let sqlx::Error::Database(db) = error else {
        return None;
    };
    match db.code().as_deref() {
        Some("23505") => Some(PgConstraintError::UniqueViolation(db.message().to_owned())),
        Some("23503") => Some(PgConstraintError::ForeignKeyViolation(
            db.message().to_owned(),
        )),
        _ => None,
    }
}
