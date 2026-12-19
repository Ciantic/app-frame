//! Filter values: boxed operands, per-column JSON decoding, and join-key codecs.

use crate::db::codec::DbArguments;
use crate::db::codec::DbCodec;
use crate::db::codec::DbRow;
use crate::db::query::Error;
use crate::schema::FilterOperator;
use chrono::DateTime;
use chrono::NaiveDate;
use chrono::Utc;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::any::Any;
use std::fmt::Debug;
use std::sync::Arc;
use uuid::Uuid;

/// One bound scalar value, object-safe over [`DbCodec`].
pub trait Bind: Debug + Send + Sync + 'static {
    /// Appends the value to the arguments of the statement being built.
    fn bind(&self, arguments: &mut DbArguments) -> Result<(), sqlx::Error>;

    /// The value as JSON, for assertions and serializing the query back to JSON.
    fn as_json(&self) -> serde_json::Value;

    /// Type-exact comparison: `100i64` does not equal `100i32`.
    fn eq_dyn(&self, other: &dyn Bind) -> bool;

    #[doc(hidden)]
    fn as_any(&self) -> &dyn Any;
}

impl<T> Bind for T
where
    T: Debug + PartialEq + Serialize + Send + Sync + 'static + DbCodec,
{
    fn bind(&self, arguments: &mut DbArguments) -> Result<(), sqlx::Error> {
        self.bind_db(arguments)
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

/// One bound list operand: a single array param on PostgreSQL, or N scalar params on SQLite.
pub trait BindList: Debug + Send + Sync + 'static {
    /// Number of elements in the list.
    fn len(&self) -> usize;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Appends the list to `arguments` (single PG array parameter, or N SQLite scalar parameters).
    fn bind_list(&self, arguments: &mut DbArguments) -> Result<(), sqlx::Error>;

    /// The list as a JSON array.
    fn as_json(&self) -> serde_json::Value;

    /// Type-exact comparison.
    fn eq_dyn(&self, other: &dyn BindList) -> bool;

    #[doc(hidden)]
    fn as_any(&self) -> &dyn Any;
}

impl<T> BindList for Vec<T>
where
    T: Debug + PartialEq + Serialize + Send + Sync + 'static + DbCodec,
{
    fn len(&self) -> usize {
        Vec::len(self)
    }

    fn bind_list(&self, arguments: &mut DbArguments) -> Result<(), sqlx::Error> {
        T::bind_list_refs(self.iter(), arguments)
    }

    fn as_json(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("a filter list serializes")
    }

    fn eq_dyn(&self, other: &dyn BindList) -> bool {
        other.as_any().downcast_ref::<Vec<T>>() == Some(self)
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

/// Whether a column type is a text type (for `contains`/`starts_with`/`ends_with` rendering).
pub(crate) fn is_text(pg_type: &str) -> bool {
    !is_array(pg_type)
        && matches!(
            base_name(pg_type).to_ascii_lowercase().as_str(),
            "text" | "varchar" | "character varying" | "bpchar" | "char" | "name" | "citext"
        )
}

/// Whether a column type is fixed-point decimal (stored as `TEXT` on SQLite and needing numeric casts).
pub(crate) fn is_numeric(pg_type: &str) -> bool {
    !is_array(pg_type)
        && matches!(
            base_name(pg_type).to_ascii_lowercase().as_str(),
            "numeric" | "decimal"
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

/// Parses a JSON array into `Vec<E>` as a [`BindList`], returning its element count.
pub fn decode_json_list<E: DeserializeOwned + Bind>(
    column: &'static str,
    pg_type: &'static str,
    operator: FilterOperator,
    value: &Value,
) -> Result<(Arc<dyn BindList>, usize), Error>
where
    Vec<E>: BindList,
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

/// Hashable join-key value extracted from a row for batched split-query matching.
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
    row: &DbRow,
    column: &str,
) -> Result<Option<JoinKeyVal>, Error> {
    if row.is_null(column)? {
        return Ok(None);
    }
    let val = match base_name(pg_type).to_ascii_lowercase().as_str() {
        "uuid" => JoinKeyVal::Uuid(Uuid::decode_db(row, column)?),
        "int2" | "smallint" => JoinKeyVal::I16(i16::decode_db(row, column)?),
        "int4" | "int" | "integer" => JoinKeyVal::I32(i32::decode_db(row, column)?),
        "int8" | "bigint" => JoinKeyVal::I64(i64::decode_db(row, column)?),
        "text" | "varchar" | "character varying" | "bpchar" | "char" | "name" | "citext" => {
            JoinKeyVal::String(String::decode_db(row, column)?)
        }
        "bool" | "boolean" => JoinKeyVal::Bool(bool::decode_db(row, column)?),
        "date" => JoinKeyVal::Date(NaiveDate::decode_db(row, column)?),
        "timestamptz" | "timestamp with time zone" => {
            JoinKeyVal::DateTime(DateTime::<Utc>::decode_db(row, column)?)
        }
        other => {
            return Err(Error::UnsupportedType {
                column: Box::leak(column.to_owned().into_boxed_str()),
                pg_type: other.to_owned(),
            });
        }
    };
    Ok(Some(val))
}

/// Binds a single `JoinKeyVal` scalar parameter (used for SQLite split-query `IN` / `VALUES` expansion).
pub(crate) fn bind_join_key_scalar(
    key: &JoinKeyVal,
    arguments: &mut DbArguments,
) -> Result<(), Error> {
    match key {
        JoinKeyVal::Uuid(v) => v.bind_db(arguments)?,
        JoinKeyVal::I16(v) => v.bind_db(arguments)?,
        JoinKeyVal::I32(v) => v.bind_db(arguments)?,
        JoinKeyVal::I64(v) => v.bind_db(arguments)?,
        JoinKeyVal::String(v) => v.bind_db(arguments)?,
        JoinKeyVal::Bool(v) => v.bind_db(arguments)?,
        JoinKeyVal::Date(v) => v.bind_db(arguments)?,
        JoinKeyVal::DateTime(v) => v.bind_db(arguments)?,
    }
    Ok(())
}

/// Binds a slice of `JoinKeyVal`s as a single PostgreSQL array parameter matching `pg_type`.
pub(crate) fn bind_join_key_array(
    pg_type: &str,
    keys: &[JoinKeyVal],
    arguments: &mut DbArguments,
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
            Uuid::bind_list_refs(vals.iter(), arguments)?;
        }
        "int2" | "smallint" => {
            let vals: Vec<i16> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::I16(v) => Some(*v),
                    _ => None,
                })
                .collect();
            i16::bind_list_refs(vals.iter(), arguments)?;
        }
        "int4" | "int" | "integer" => {
            let vals: Vec<i32> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::I32(v) => Some(*v),
                    _ => None,
                })
                .collect();
            i32::bind_list_refs(vals.iter(), arguments)?;
        }
        "int8" | "bigint" => {
            let vals: Vec<i64> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::I64(v) => Some(*v),
                    _ => None,
                })
                .collect();
            i64::bind_list_refs(vals.iter(), arguments)?;
        }
        "text" | "varchar" | "character varying" | "bpchar" | "char" | "name" | "citext" => {
            let vals: Vec<String> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::String(v) => Some(v.clone()),
                    _ => None,
                })
                .collect();
            String::bind_list_refs(vals.iter(), arguments)?;
        }
        "bool" | "boolean" => {
            let vals: Vec<bool> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::Bool(v) => Some(*v),
                    _ => None,
                })
                .collect();
            bool::bind_list_refs(vals.iter(), arguments)?;
        }
        "date" => {
            let vals: Vec<NaiveDate> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::Date(v) => Some(*v),
                    _ => None,
                })
                .collect();
            NaiveDate::bind_list_refs(vals.iter(), arguments)?;
        }
        "timestamptz" | "timestamp with time zone" => {
            let vals: Vec<DateTime<Utc>> = keys
                .iter()
                .filter_map(|k| match k {
                    JoinKeyVal::DateTime(v) => Some(*v),
                    _ => None,
                })
                .collect();
            DateTime::<Utc>::bind_list_refs(vals.iter(), arguments)?;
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
