//! Filter values: one boxed value per operand, per-column JSON decoding, and join-key codecs.

use crate::db::query::Error;
use crate::schema::FilterOperator;
use chrono::DateTime;
use chrono::NaiveDate;
use chrono::Utc;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sqlx::Arguments;
use sqlx::Encode;
use sqlx::Row;
use sqlx::Type;
use sqlx::postgres::PgArguments;
use sqlx::postgres::PgRow;
use sqlx::postgres::Postgres;
use std::any::Any;
use std::fmt::Debug;
use std::sync::Arc;
use uuid::Uuid;

/// One bound value, object-safe over sqlx's `Type` and `Encode`; a transparent sqlx newtype needs no extra impl.
pub trait Bind: Debug + Send + Sync + 'static {
    /// Appends the value to the arguments of the statement being built.
    fn bind(&self, arguments: &mut PgArguments) -> Result<(), sqlx::Error>;

    /// The value as JSON, for a readable assertion and for serializing the query back to the payload it came from.
    fn as_json(&self) -> serde_json::Value;

    /// Type-exact comparison: `100i64` does not equal `100i32`.
    fn eq_dyn(&self, other: &dyn Bind) -> bool;

    #[doc(hidden)]
    fn as_any(&self) -> &dyn Any;
}

impl<T> Bind for T
where
    T: Debug
        + PartialEq
        + Serialize
        + Send
        + Sync
        + 'static
        + Type<Postgres>
        + for<'q> Encode<'q, Postgres>,
{
    fn bind(&self, arguments: &mut PgArguments) -> Result<(), sqlx::Error> {
        arguments.add(self).map_err(sqlx::Error::Encode)
    }

    fn as_json(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("a filter value serializes")
    }

    fn eq_dyn(&self, other: &dyn Bind) -> bool {
        other.as_any().downcast_ref::<T>() == Some(self)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Whether the column holds an array.
pub(crate) fn is_array(pg_type: &str) -> bool {
    pg_type.trim().ends_with("[]")
}

/// The element type of an array column type, or the type itself.
pub(crate) fn element_pg_type(pg_type: &'static str) -> &'static str {
    match pg_type.trim().strip_suffix("[]") {
        Some(element) => element.trim(),
        None => pg_type.trim(),
    }
}

/// The type name without its array suffix and its length modifier, so `varchar(20)[]` becomes `varchar`.
pub(crate) fn base_name(pg_type: &str) -> &str {
    let trimmed = pg_type.trim();
    let elem = trimmed.strip_suffix("[]").map_or(trimmed, str::trim);

    match elem.split_once('(') {
        Some((base, _)) => base.trim(),
        None => elem,
    }
}

/// Whether a PostgreSQL type is a text type (for `contains`/`starts_with`/`ends_with` rendering).
pub(crate) fn is_text(pg_type: &str) -> bool {
    !is_array(pg_type)
        && matches!(
            base_name(pg_type).to_ascii_lowercase().as_str(),
            "text" | "varchar" | "character varying" | "bpchar" | "char" | "name" | "citext"
        )
}

/// The JSON kind of a value, for an error that says what arrived.
pub(crate) fn describe(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// The JSON shape a type parses from, so a wrong shape is reported as the column's type rather than serde's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    Bool,
    Number,
    Text,
    Any,
}

impl Shape {
    fn for_pg_type(pg_type: &str) -> Self {
        match base_name(pg_type).to_ascii_lowercase().as_str() {
            "bool" | "boolean" => Shape::Bool,
            "int2" | "smallint" | "int4" | "int" | "integer" | "int8" | "bigint" | "float4"
            | "real" | "float8" | "double precision" => Shape::Number,
            "text"
            | "varchar"
            | "character varying"
            | "bpchar"
            | "char"
            | "name"
            | "citext"
            | "uuid"
            | "date"
            | "timestamptz"
            | "timestamp with time zone" => Shape::Text,
            _ => Shape::Any,
        }
    }

    fn accepts(self, value: &Value, array: bool) -> bool {
        if array {
            return value.is_array();
        }

        match self {
            Shape::Bool => value.is_boolean(),
            Shape::Number => value.is_number(),
            Shape::Text => value.is_string(),
            Shape::Any => true,
        }
    }
}

/// Parses one JSON value into `T`, blaming the column for a wrong shape or malformed value.
pub fn decode_json_scalar<T: DeserializeOwned + Bind>(
    column: &'static str,
    pg_type: &'static str,
    value: &Value,
) -> Result<Arc<dyn Bind>, Error> {
    let shape = Shape::for_pg_type(pg_type);
    if !shape.accepts(value, is_array(pg_type)) {
        return Err(Error::WrongType {
            column,
            pg_type: pg_type.to_owned(),
            actual: describe(value).to_owned(),
        });
    }

    match T::deserialize(value) {
        Ok(parsed) => Ok(Arc::new(parsed)),
        Err(error) => Err(Error::InvalidValue {
            column,
            pg_type: pg_type.to_owned(),
            reason: without_position(&error),
        }),
    }
}

/// Parses a JSON array into `Vec<E>` as one bound array parameter, returning its element count.
pub fn decode_json_list<E: DeserializeOwned + Bind>(
    column: &'static str,
    pg_type: &'static str,
    operator: FilterOperator,
    value: &Value,
) -> Result<(Arc<dyn Bind>, usize), Error>
where
    Vec<E>: Bind,
{
    let Some(items) = value.as_array() else {
        return Err(Error::WrongShape {
            operator,
            expected: "a list",
            actual: describe(value).to_owned(),
        });
    };

    let elem_shape = Shape::for_pg_type(element_pg_type(pg_type));
    for item in items {
        if !elem_shape.accepts(item, false) {
            return Err(Error::WrongType {
                column,
                pg_type: pg_type.to_owned(),
                actual: describe(item).to_owned(),
            });
        }
    }

    match serde_json::from_value::<Vec<E>>(value.clone()) {
        Ok(parsed) => {
            let len = parsed.len();
            Ok((Arc::new(parsed), len))
        }
        Err(error) => Err(Error::InvalidValue {
            column,
            pg_type: pg_type.to_owned(),
            reason: without_position(&error),
        }),
    }
}

fn without_position(error: &serde_json::Error) -> String {
    let message = error.to_string();

    match message.find(" at line ") {
        Some(position) => message[..position].to_owned(),
        None => message,
    }
}

/// Hashable join-key value extracted from a PostgreSQL row for batched split-query matching.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum JoinKeyVal {
    Uuid(Uuid),
    I16(i16),
    I32(i32),
    I64(i64),
    String(String),
    Bool(bool),
    Date(NaiveDate),
    DateTime(DateTime<Utc>),
}

/// Extracts a join-key column from `row`, returning `None` if the value is SQL `NULL`.
pub(crate) fn extract_join_key(
    pg_type: &str,
    row: &PgRow,
    column: &str,
) -> Result<Option<JoinKeyVal>, Error> {
    let val = match base_name(pg_type).to_ascii_lowercase().as_str() {
        "uuid" => row
            .try_get::<Option<Uuid>, _>(column)?
            .map(JoinKeyVal::Uuid),
        "int2" | "smallint" => row.try_get::<Option<i16>, _>(column)?.map(JoinKeyVal::I16),
        "int4" | "int" | "integer" => row.try_get::<Option<i32>, _>(column)?.map(JoinKeyVal::I32),
        "int8" | "bigint" => row.try_get::<Option<i64>, _>(column)?.map(JoinKeyVal::I64),
        "text" | "varchar" | "character varying" | "bpchar" | "char" | "name" | "citext" => row
            .try_get::<Option<String>, _>(column)?
            .map(JoinKeyVal::String),
        "bool" | "boolean" => row
            .try_get::<Option<bool>, _>(column)?
            .map(JoinKeyVal::Bool),
        "date" => row
            .try_get::<Option<NaiveDate>, _>(column)?
            .map(JoinKeyVal::Date),
        "timestamptz" | "timestamp with time zone" => row
            .try_get::<Option<DateTime<Utc>>, _>(column)?
            .map(JoinKeyVal::DateTime),
        other => {
            return Err(Error::UnsupportedType {
                column: Box::leak(column.to_owned().into_boxed_str()),
                pg_type: other.to_owned(),
            });
        }
    };
    Ok(val)
}

/// Binds a slice of `JoinKeyVal`s as a single PostgreSQL array parameter matching `pg_type`.
pub(crate) fn bind_join_key_array(
    pg_type: &str,
    keys: &[JoinKeyVal],
    arguments: &mut PgArguments,
) -> Result<(), Error> {
    match base_name(pg_type).to_ascii_lowercase().as_str() {
        "uuid" => {
            let vals: Vec<Uuid> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::Uuid(v) => Some(*v),
                    _ => None,
                })
                .collect();
            arguments.add(vals).map_err(sqlx::Error::Encode)?;
        }
        "int2" | "smallint" => {
            let vals: Vec<i16> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::I16(v) => Some(*v),
                    _ => None,
                })
                .collect();
            arguments.add(vals).map_err(sqlx::Error::Encode)?;
        }
        "int4" | "int" | "integer" => {
            let vals: Vec<i32> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::I32(v) => Some(*v),
                    _ => None,
                })
                .collect();
            arguments.add(vals).map_err(sqlx::Error::Encode)?;
        }
        "int8" | "bigint" => {
            let vals: Vec<i64> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::I64(v) => Some(*v),
                    _ => None,
                })
                .collect();
            arguments.add(vals).map_err(sqlx::Error::Encode)?;
        }
        "text" | "varchar" | "character varying" | "bpchar" | "char" | "name" | "citext" => {
            let vals: Vec<String> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::String(v) => Some(v.clone()),
                    _ => None,
                })
                .collect();
            arguments.add(vals).map_err(sqlx::Error::Encode)?;
        }
        "bool" | "boolean" => {
            let vals: Vec<bool> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::Bool(v) => Some(*v),
                    _ => None,
                })
                .collect();
            arguments.add(vals).map_err(sqlx::Error::Encode)?;
        }
        "date" => {
            let vals: Vec<NaiveDate> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::Date(v) => Some(*v),
                    _ => None,
                })
                .collect();
            arguments.add(vals).map_err(sqlx::Error::Encode)?;
        }
        "timestamptz" | "timestamp with time zone" => {
            let vals: Vec<DateTime<Utc>> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::DateTime(v) => Some(*v),
                    _ => None,
                })
                .collect();
            arguments.add(vals).map_err(sqlx::Error::Encode)?;
        }
        other => {
            return Err(Error::UnsupportedType {
                column: "join_key",
                pg_type: other.to_owned(),
            });
        }
    }
    Ok(())
}
