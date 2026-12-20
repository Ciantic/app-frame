use crate::db::ArrayElement;
use crate::db::DbArguments;
use chrono::DateTime;
use chrono::NaiveDate;
use chrono::Utc;
use rust_decimal::Decimal;
use serde::Serialize;
use sqlx::postgres::PgArguments;
use sqlx::postgres::Postgres;
use uuid::Uuid;

pub(crate) fn pg_add<'q, T>(args: &mut PgArguments, value: T) -> Result<(), sqlx::Error>
where
    T: sqlx::Type<Postgres> + sqlx::Encode<'q, Postgres>,
{
    use sqlx::Arguments as _;
    args.add(value).map_err(sqlx::Error::Encode)
}

/// Encodes a slice of serializable elements as a PostgreSQL array literal string.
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

/// Whether a PostgreSQL column type is an array type (e.g. `text[]`).
pub(super) fn is_array_pg_type(pg_type: &str) -> bool {
    pg_type.trim().ends_with("[]")
}

pub trait PgColumn: Sized {
    fn bind_column<'a>(
        values: impl Iterator<Item = Option<&'a Self>>,
        args: &mut PgArguments,
    ) -> sqlx::Result<()>
    where
        Self: 'a;
}

pub fn bind_column<'a, T: PgColumn + 'a>(
    values: impl Iterator<Item = Option<&'a T>>,
    args: &mut DbArguments,
) -> sqlx::Result<()> {
    match args {
        DbArguments::Pg(pg) => T::bind_column(values, pg),
        #[cfg(feature = "sqlite")]
        DbArguments::Sqlite(_) => Err(sqlx::Error::Protocol(
            "expected PostgreSQL arguments".into(),
        )),
    }
}

macro_rules! scalar_columns {
    ($($ty:ty),*) => {$(
        impl PgColumn for $ty {
            fn bind_column<'a>(
                values: impl Iterator<Item = Option<&'a Self>>,
                args: &mut PgArguments,
            ) -> sqlx::Result<()> where Self: 'a {
                pg_add(args, values.collect::<Vec<_>>())
            }
        }
    )*};
}

scalar_columns!(
    String,
    bool,
    i16,
    i32,
    i64,
    f32,
    f64,
    Uuid,
    Decimal,
    DateTime<Utc>,
    NaiveDate,
    serde_json::Value,
    Vec<u8>
);

impl<E: ArrayElement> PgColumn for Vec<E> {
    fn bind_column<'a>(
        values: impl Iterator<Item = Option<&'a Self>>,
        args: &mut PgArguments,
    ) -> sqlx::Result<()>
    where
        Self: 'a,
    {
        let literals: Vec<_> = values
            .map(|v| v.map(|elems| to_pg_array_literal(elems)))
            .collect();
        pg_add(args, literals)
    }
}
