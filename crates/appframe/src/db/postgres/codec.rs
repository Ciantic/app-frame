use crate::db::ArrayElement;
use crate::db::DbArguments;
use chrono::DateTime;
use chrono::NaiveDate;
use chrono::Utc;
use rust_decimal::Decimal;
use serde::Serialize;
use sqlx::Row;
use sqlx::postgres::PgArguments;
use sqlx::postgres::PgHasArrayType;
use sqlx::postgres::PgRow;
use sqlx::postgres::Postgres;
use uuid::Uuid;

pub(crate) fn pg_add<'q, T>(args: &mut PgArguments, value: T) -> Result<(), sqlx::Error>
where
    T: sqlx::Type<Postgres> + sqlx::Encode<'q, Postgres>,
{
    use sqlx::Arguments as _;
    args.add(value).map_err(sqlx::Error::Encode)
}

pub(crate) trait PgValue: Sized {
    fn bind_pg(&self, args: &mut PgArguments) -> sqlx::Result<()>;

    fn bind_pg_null(args: &mut PgArguments) -> sqlx::Result<()>;

    fn decode_pg(row: &PgRow, col: &str) -> sqlx::Result<Self>;

    fn bind_pg_list_refs<'a>(
        values: impl Iterator<Item = &'a Self>,
        args: &mut PgArguments,
    ) -> sqlx::Result<()>
    where
        Self: 'a;
}

pub trait PgArrayElement: Sized {
    fn bind_pg_vec(values: &[Self], args: &mut PgArguments) -> sqlx::Result<()>;

    fn bind_pg_vec_null(args: &mut PgArguments) -> sqlx::Result<()>;

    fn decode_pg_vec(row: &PgRow, col: &str) -> sqlx::Result<Vec<Self>>;
}

macro_rules! impl_pg_scalar {
    ($($ty:ty),* $(,)?) => {
        $(
            impl PgValue for $ty {
                fn bind_pg(&self, args: &mut PgArguments) -> sqlx::Result<()> {
                    pg_add(args, self.clone())
                }

                fn bind_pg_null(args: &mut PgArguments) -> sqlx::Result<()> {
                    pg_add(args, Option::<Self>::None)
                }

                fn decode_pg(row: &PgRow, col: &str) -> sqlx::Result<Self> {
                    row.try_get(col)
                }

                fn bind_pg_list_refs<'a>(
                    values: impl Iterator<Item = &'a Self>,
                    args: &mut PgArguments,
                ) -> sqlx::Result<()>
                where
                    Self: 'a,
                {
                    let list: Vec<&'a Self> = values.collect();
                    pg_add(args, list)
                }
            }
        )*
    };
}

macro_rules! impl_pg_array_element {
    ($($ty:ty),* $(,)?) => {
        $(
            impl PgArrayElement for $ty
            where
                $ty: Clone + Sync + sqlx::Type<Postgres> + PgHasArrayType,
            {
                fn bind_pg_vec(values: &[Self], args: &mut PgArguments) -> sqlx::Result<()> {
                    pg_add(args, values.to_vec())
                }

                fn bind_pg_vec_null(args: &mut PgArguments) -> sqlx::Result<()> {
                    pg_add(args, Option::<Vec<Self>>::None)
                }

                fn decode_pg_vec(row: &PgRow, col: &str) -> sqlx::Result<Vec<Self>> {
                    row.try_get(col)
                }
            }
        )*
    };
}

impl_pg_scalar!(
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

impl_pg_array_element!(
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
    serde_json::Value
);

impl<E: ArrayElement> PgValue for Vec<E> {
    fn bind_pg(&self, args: &mut PgArguments) -> sqlx::Result<()> {
        E::bind_pg_vec(self, args)
    }

    fn bind_pg_null(args: &mut PgArguments) -> sqlx::Result<()> {
        E::bind_pg_vec_null(args)
    }

    fn decode_pg(row: &PgRow, col: &str) -> sqlx::Result<Self> {
        E::decode_pg_vec(row, col)
    }

    fn bind_pg_list_refs<'a>(
        _values: impl Iterator<Item = &'a Self>,
        _args: &mut PgArguments,
    ) -> sqlx::Result<()>
    where
        Self: 'a,
    {
        Err(sqlx::Error::Protocol(
            "nested array list binding is not supported".into(),
        ))
    }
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
