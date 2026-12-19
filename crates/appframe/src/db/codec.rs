//! Dialect-aware row, argument, and per-backend value codec abstractions.

use crate::db::Dialect;
#[cfg(feature = "postgres")]
use crate::db::postgres::codec::pg_add;
#[cfg(feature = "postgres")]
use crate::db::postgres::codec::to_pg_array_literal;
#[cfg(feature = "sqlite")]
use crate::db::sqlite::codec::SqliteValue;
#[cfg(feature = "sqlite")]
use crate::db::sqlite::codec::sqlite_add;
use chrono::DateTime;
use chrono::NaiveDate;
use chrono::Utc;
use rust_decimal::Decimal;
use serde::Serialize;
use serde::de::DeserializeOwned;
#[cfg(feature = "postgres")]
use sqlx::postgres::PgArguments;
#[cfg(feature = "postgres")]
use sqlx::postgres::PgHasArrayType;
#[cfg(feature = "postgres")]
use sqlx::postgres::PgRow;
#[cfg(feature = "postgres")]
use sqlx::postgres::Postgres;
#[cfg(feature = "sqlite")]
use sqlx::sqlite::SqliteArguments;
#[cfg(feature = "sqlite")]
use sqlx::sqlite::SqliteRow;
use std::fmt;
use uuid::Uuid;

/// Canonical UTC RFC3339 format used for SQLite `TEXT` timestamps so lexical order matches time.
pub const SQLITE_TIMESTAMP_FORMAT: &str = "%Y-%m-%dT%H:%M:%S%.6fZ";

/// SQLite default expression producing the exact format of [`SQLITE_TIMESTAMP_FORMAT`].
pub const SQLITE_NOW_EXPR: &str = "(strftime('%Y-%m-%dT%H:%M:%f000Z', 'now'))";

/// Database row wrapper over enabled `sqlx` backends.
pub enum DbRow {
    #[cfg(feature = "postgres")]
    Pg(PgRow),
    #[cfg(feature = "sqlite")]
    Sqlite(SqliteRow),
}

impl DbRow {
    pub fn dialect(&self) -> Dialect {
        match self {
            #[cfg(feature = "postgres")]
            DbRow::Pg(_) => Dialect::Postgres,
            #[cfg(feature = "sqlite")]
            DbRow::Sqlite(_) => Dialect::Sqlite,
        }
    }

    pub fn has_column(&self, name: &str) -> bool {
        use sqlx::Column as _;
        use sqlx::Row as _;
        match self {
            #[cfg(feature = "postgres")]
            DbRow::Pg(row) => row.columns().iter().any(|col| col.name() == name),
            #[cfg(feature = "sqlite")]
            DbRow::Sqlite(row) => row.columns().iter().any(|col| col.name() == name),
        }
    }

    pub fn is_null(&self, col: &str) -> Result<bool, sqlx::Error> {
        use sqlx::Row as _;
        use sqlx::ValueRef as _;
        match self {
            #[cfg(feature = "postgres")]
            DbRow::Pg(row) => Ok(row.try_get_raw(col)?.is_null()),
            #[cfg(feature = "sqlite")]
            DbRow::Sqlite(row) => Ok(row.try_get_raw(col)?.is_null()),
        }
    }

    #[cfg(feature = "postgres")]
    pub fn as_pg(&self) -> Option<&PgRow> {
        match self {
            DbRow::Pg(row) => Some(row),
            #[cfg(feature = "sqlite")]
            DbRow::Sqlite(_) => None,
        }
    }

    #[cfg(feature = "sqlite")]
    pub fn as_sqlite(&self) -> Option<&SqliteRow> {
        match self {
            DbRow::Sqlite(row) => Some(row),
            #[cfg(feature = "postgres")]
            DbRow::Pg(_) => None,
        }
    }
}

impl fmt::Debug for DbRow {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("DbRow")
            .field(&self.dialect())
            .finish()
    }
}

/// Database argument buffer wrapper over enabled `sqlx` backends.
pub enum DbArguments {
    #[cfg(feature = "postgres")]
    Pg(PgArguments),
    #[cfg(feature = "sqlite")]
    Sqlite(SqliteArguments),
}

impl DbArguments {
    pub fn for_dialect(dialect: Dialect) -> Self {
        match dialect {
            #[cfg(feature = "postgres")]
            Dialect::Postgres => DbArguments::Pg(PgArguments::default()),
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => DbArguments::Sqlite(SqliteArguments::default()),
        }
    }

    pub fn dialect(&self) -> Dialect {
        match self {
            #[cfg(feature = "postgres")]
            DbArguments::Pg(_) => Dialect::Postgres,
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(_) => Dialect::Sqlite,
        }
    }
}

impl Default for DbArguments {
    fn default() -> Self {
        Self::for_dialect(Dialect::default_compiled())
    }
}

impl fmt::Debug for DbArguments {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("DbArguments")
            .field(&self.dialect())
            .finish()
    }
}

/// Decodes a struct or tuple from a [`DbRow`].
pub trait FromDbRow: Sized {
    fn from_db_row(row: &DbRow) -> Result<Self, sqlx::Error>;
}

impl FromDbRow for () {
    fn from_db_row(_row: &DbRow) -> Result<Self, sqlx::Error> {
        Ok(())
    }
}

/// Per-backend encoder/decoder owned by `appframe` so foreign types need no wrapper structs.
pub trait DbCodec: Sized {
    fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error>;

    fn bind_null(args: &mut DbArguments) -> Result<(), sqlx::Error>;

    fn decode_db(row: &DbRow, col: &str) -> Result<Self, sqlx::Error>;

    fn bind_pg_column<'a>(
        values: impl Iterator<Item = Option<&'a Self>>,
        args: &mut DbArguments,
    ) -> Result<(), sqlx::Error>
    where
        Self: 'a;

    fn bind_list_refs<'a>(
        values: impl Iterator<Item = &'a Self>,
        args: &mut DbArguments,
    ) -> Result<(), sqlx::Error>
    where
        Self: 'a;
}

/// Marker trait for element types stored in `Vec<E>` array columns (excludes `u8` so `Vec<u8>` is BLOB/bytea).
pub trait ArrayElement: DbCodec + Serialize + DeserializeOwned {}

macro_rules! impl_scalar_codec {
    ($($ty:ty),* $(,)?) => {
        $(
            impl DbCodec for $ty {
                fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error> {
                    match args {
                        #[cfg(feature = "postgres")]
                        DbArguments::Pg(pg) => pg_add(pg, self.clone()),
                        #[cfg(feature = "sqlite")]
                        DbArguments::Sqlite(sq) => self.bind_sqlite(sq),
                    }
                }

                fn bind_null(args: &mut DbArguments) -> Result<(), sqlx::Error> {
                    match args {
                        #[cfg(feature = "postgres")]
                        DbArguments::Pg(pg) => pg_add(pg, Option::<Self>::None),
                        #[cfg(feature = "sqlite")]
                        DbArguments::Sqlite(sq) => sqlite_add(sq, Option::<String>::None),
                    }
                }

                fn decode_db(row: &DbRow, col: &str) -> Result<Self, sqlx::Error> {
                    #[cfg(feature="postgres")]
                    use sqlx::Row as _;
                    match row {
                        #[cfg(feature = "postgres")]
                        DbRow::Pg(pg) => pg.try_get(col),
                        #[cfg(feature = "sqlite")]
                        DbRow::Sqlite(sq) => Self::decode_sqlite(sq, col),
                    }
                }

                fn bind_pg_column<'a>(
                    values: impl Iterator<Item = Option<&'a Self>>,
                    args: &mut DbArguments,
                ) -> Result<(), sqlx::Error>
                where
                    Self: 'a,
                {
                    match args {
                        #[cfg(feature = "postgres")]
                        DbArguments::Pg(pg) => {
                            let col: Vec<Option<&'a Self>> = values.collect();
                            pg_add(pg, col)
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

                fn bind_list_refs<'a>(
                    values: impl Iterator<Item = &'a Self>,
                    args: &mut DbArguments,
                ) -> Result<(), sqlx::Error>
                where
                    Self: 'a,
                {
                    match args {
                        #[cfg(feature = "postgres")]
                        DbArguments::Pg(pg) => {
                            let list: Vec<&'a Self> = values.collect();
                            pg_add(pg, list)
                        }
                        #[cfg(feature = "sqlite")]
                        DbArguments::Sqlite(sq) => {
                            for value in values {
                                value.bind_sqlite(sq)?;
                            }
                            Ok(())
                        }
                    }
                }
            }

        )*
    };
}

impl_scalar_codec!(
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
impl ArrayElement for String {}
impl ArrayElement for bool {}
impl ArrayElement for i16 {}
impl ArrayElement for i32 {}
impl ArrayElement for i64 {}
impl ArrayElement for f32 {}
impl ArrayElement for f64 {}
impl ArrayElement for Uuid {}
impl ArrayElement for Decimal {}
impl ArrayElement for DateTime<Utc> {}
impl ArrayElement for NaiveDate {}
impl ArrayElement for serde_json::Value {}

impl<T: DbCodec> DbCodec for Option<T> {
    fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match self {
            Some(value) => value.bind_db(args),
            None => T::bind_null(args),
        }
    }

    fn bind_null(args: &mut DbArguments) -> Result<(), sqlx::Error> {
        T::bind_null(args)
    }

    fn decode_db(row: &DbRow, col: &str) -> Result<Self, sqlx::Error> {
        if row.is_null(col)? {
            return Ok(None);
        }
        T::decode_db(row, col).map(Some)
    }

    fn bind_pg_column<'a>(
        _values: impl Iterator<Item = Option<&'a Self>>,
        _args: &mut DbArguments,
    ) -> Result<(), sqlx::Error>
    where
        Self: 'a,
    {
        Err(sqlx::Error::Protocol(
            "nested Option column-array binding is not supported".into(),
        ))
    }

    fn bind_list_refs<'a>(
        _values: impl Iterator<Item = &'a Self>,
        _args: &mut DbArguments,
    ) -> Result<(), sqlx::Error>
    where
        Self: 'a,
    {
        Err(sqlx::Error::Protocol(
            "Option list binding is not supported".into(),
        ))
    }
}

#[cfg(feature = "postgres")]
impl<E> DbCodec for Vec<E>
where
    E: ArrayElement
        + Clone
        + Sync
        + sqlx::Type<Postgres>
        + PgHasArrayType
        + for<'q> sqlx::Encode<'q, Postgres>
        + for<'r> sqlx::Decode<'r, Postgres>,
{
    fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            DbArguments::Pg(pg) => pg_add(pg, self.clone()),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => {
                let text = serde_json::to_string(self)
                    .map_err(|err| sqlx::Error::Encode(Box::new(err)))?;
                sqlite_add(sq, text)
            }
        }
    }

    fn bind_null(args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            DbArguments::Pg(pg) => pg_add(pg, Option::<Self>::None),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => sqlite_add(sq, Option::<String>::None),
        }
    }

    fn decode_db(row: &DbRow, col: &str) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;
        match row {
            DbRow::Pg(pg) => pg.try_get(col),
            #[cfg(feature = "sqlite")]
            DbRow::Sqlite(sq) => {
                let text: String = sq.try_get(col)?;
                serde_json::from_str(&text).map_err(|err| sqlx::Error::Decode(Box::new(err)))
            }
        }
    }

    fn bind_pg_column<'a>(
        values: impl Iterator<Item = Option<&'a Self>>,
        args: &mut DbArguments,
    ) -> Result<(), sqlx::Error>
    where
        Self: 'a,
    {
        match args {
            DbArguments::Pg(pg) => {
                let col: Vec<Option<String>> = values
                    .map(|opt| opt.map(|elems| to_pg_array_literal(elems)))
                    .collect();
                pg_add(pg, col)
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

    fn bind_list_refs<'a>(
        _values: impl Iterator<Item = &'a Self>,
        _args: &mut DbArguments,
    ) -> Result<(), sqlx::Error>
    where
        Self: 'a,
    {
        Err(sqlx::Error::Protocol(
            "nested array list binding is not supported".into(),
        ))
    }
}

#[cfg(all(not(feature = "postgres"), feature = "sqlite"))]
impl<E> DbCodec for Vec<E>
where
    E: ArrayElement,
{
    fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            DbArguments::Sqlite(sq) => {
                let text = serde_json::to_string(self)
                    .map_err(|err| sqlx::Error::Encode(Box::new(err)))?;
                sqlite_add(sq, text)
            }
        }
    }

    fn bind_null(args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            DbArguments::Sqlite(sq) => sqlite_add(sq, Option::<String>::None),
        }
    }

    fn decode_db(row: &DbRow, col: &str) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;
        match row {
            DbRow::Sqlite(sq) => {
                let text: String = sq.try_get(col)?;
                serde_json::from_str(&text).map_err(|err| sqlx::Error::Decode(Box::new(err)))
            }
        }
    }

    fn bind_pg_column<'a>(
        _values: impl Iterator<Item = Option<&'a Self>>,
        _args: &mut DbArguments,
    ) -> Result<(), sqlx::Error>
    where
        Self: 'a,
    {
        Err(sqlx::Error::Protocol(
            "column-array binding is only supported on PostgreSQL".into(),
        ))
    }

    fn bind_list_refs<'a>(
        _values: impl Iterator<Item = &'a Self>,
        _args: &mut DbArguments,
    ) -> Result<(), sqlx::Error>
    where
        Self: 'a,
    {
        Err(sqlx::Error::Protocol(
            "nested array list binding is not supported".into(),
        ))
    }
}
