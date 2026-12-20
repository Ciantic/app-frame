//! Filter values: boxed operands, per-column JSON decoding, and join-key codecs.

use crate::db::codec::DbArguments;
use crate::db::codec::DbCodec;
use crate::db::codec::DbRow;
use crate::db::codec::ScalarKind;
use crate::db::codec::ValueKind;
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
    fn for_scalar(kind: ScalarKind) -> Self {
        match kind {
            ScalarKind::Bool => Shape::Bool,
            ScalarKind::Int16
            | ScalarKind::Int32
            | ScalarKind::Int64
            | ScalarKind::Float32
            | ScalarKind::Float64 => Shape::Number,
            ScalarKind::Text | ScalarKind::Uuid | ScalarKind::Date | ScalarKind::DateTime => {
                Shape::Text
            }
            ScalarKind::Decimal | ScalarKind::Json | ScalarKind::Bytes => Shape::Any,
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
pub fn decode_json_scalar<T: DeserializeOwned + Bind + DbCodec>(
    column: &'static str,
    value: &Value,
) -> Result<Arc<dyn Bind>, Error> {
    let kind = T::VALUE_KIND;
    let shape = Shape::for_scalar(kind.element());
    if !shape.accepts(value, kind.is_array()) {
        return Err(Error::WrongType {
            column,
            value_type: kind.as_str(),
            actual: describe(value).to_owned(),
        });
    }

    match T::deserialize(value) {
        Ok(parsed) => Ok(Arc::new(parsed)),
        Err(error) => Err(Error::InvalidValue {
            column,
            value_type: kind.as_str(),
            reason: without_position(&error),
        }),
    }
}

/// Parses a JSON array into `Vec<E>` as a [`BindList`], returning its element count.
pub fn decode_json_list<E: DeserializeOwned + Bind + DbCodec>(
    column: &'static str,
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

    let elem_kind = E::VALUE_KIND.element();
    let elem_shape = Shape::for_scalar(elem_kind);
    for item in items {
        if !elem_shape.accepts(item, false) {
            return Err(Error::WrongType {
                column,
                value_type: E::VALUE_KIND.as_str(),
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
            value_type: E::VALUE_KIND.as_str(),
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
    kind: ValueKind,
    row: &DbRow,
    column: &str,
) -> Result<Option<JoinKeyVal>, Error> {
    if row.is_null(column)? {
        return Ok(None);
    }
    let val = match kind {
        ValueKind::Scalar(ScalarKind::Uuid) => JoinKeyVal::Uuid(Uuid::decode_db(row, column)?),
        ValueKind::Scalar(ScalarKind::Int16) => JoinKeyVal::I16(i16::decode_db(row, column)?),
        ValueKind::Scalar(ScalarKind::Int32) => JoinKeyVal::I32(i32::decode_db(row, column)?),
        ValueKind::Scalar(ScalarKind::Int64) => JoinKeyVal::I64(i64::decode_db(row, column)?),
        ValueKind::Scalar(ScalarKind::Text) => JoinKeyVal::String(String::decode_db(row, column)?),
        ValueKind::Scalar(ScalarKind::Bool) => JoinKeyVal::Bool(bool::decode_db(row, column)?),
        ValueKind::Scalar(ScalarKind::Date) => JoinKeyVal::Date(NaiveDate::decode_db(row, column)?),
        ValueKind::Scalar(ScalarKind::DateTime) => {
            JoinKeyVal::DateTime(DateTime::<Utc>::decode_db(row, column)?)
        }
        other => {
            return Err(Error::UnsupportedType {
                column: Box::leak(column.to_owned().into_boxed_str()),
                value_type: other.as_str(),
            });
        }
    };
    Ok(Some(val))
}
