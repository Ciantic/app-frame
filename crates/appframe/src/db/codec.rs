//! Dialect-aware row, argument, and per-backend value codec abstractions.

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
#[cfg(feature = "sqlite")]
use std::str::FromStr;
use uuid::Uuid;

/// Active SQL backend dialect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Dialect {
    #[cfg(feature = "postgres")]
    Postgres,
    #[cfg(feature = "sqlite")]
    Sqlite,
}

impl Dialect {
    /// Returns the default compiled dialect (PostgreSQL when enabled, otherwise SQLite).
    pub const fn default_compiled() -> Self {
        #[cfg(feature = "postgres")]
        {
            return Dialect::Postgres;
        }
        #[cfg(all(not(feature = "postgres"), feature = "sqlite"))]
        {
            return Dialect::Sqlite;
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            #[cfg(feature = "postgres")]
            Dialect::Postgres => "postgres",
            #[cfg(feature = "sqlite")]
            Dialect::Sqlite => "sqlite",
        }
    }

    pub const fn is_postgres(self) -> bool {
        #[cfg(feature = "postgres")]
        if matches!(self, Dialect::Postgres) {
            return true;
        }
        false
    }

    pub const fn is_sqlite(self) -> bool {
        #[cfg(feature = "sqlite")]
        if matches!(self, Dialect::Sqlite) {
            return true;
        }
        false
    }
}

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

#[cfg(feature = "postgres")]
fn pg_add<'q, T>(args: &mut PgArguments, value: T) -> Result<(), sqlx::Error>
where
    T: sqlx::Type<Postgres> + sqlx::Encode<'q, Postgres>,
{
    use sqlx::Arguments as _;
    args.add(value).map_err(sqlx::Error::Encode)
}

#[cfg(feature = "sqlite")]
fn sqlite_add<T>(args: &mut SqliteArguments, value: T) -> Result<(), sqlx::Error>
where
    T: sqlx::Type<sqlx::Sqlite> + sqlx::Encode<'static, sqlx::Sqlite>,
{
    use sqlx::Arguments as _;
    args.add(value).map_err(sqlx::Error::Encode)
}

macro_rules! impl_scalar_codec {
    ($($ty:ty),* $(,)?) => {
        $(
            impl DbCodec for $ty {
                fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error> {
                    match args {
                        #[cfg(feature = "postgres")]
                        DbArguments::Pg(pg) => pg_add(pg, self.clone()),
                        #[cfg(feature = "sqlite")]
                        DbArguments::Sqlite(sq) => sqlite_add(sq, self.clone()),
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
                    use sqlx::Row as _;
                    match row {
                        #[cfg(feature = "postgres")]
                        DbRow::Pg(pg) => pg.try_get(col),
                        #[cfg(feature = "sqlite")]
                        DbRow::Sqlite(sq) => sq.try_get(col),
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
                                sqlite_add(sq, value.clone())?;
                            }
                            Ok(())
                        }
                    }
                }
            }

            impl ArrayElement for $ty {}
        )*
    };
}

impl_scalar_codec!(String, bool, i16, i32, i64, f32, f64);

impl DbCodec for Uuid {
    fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => pg_add(pg, *self),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => sqlite_add(sq, self.hyphenated().to_string()),
        }
    }

    fn bind_null(args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => pg_add(pg, Option::<Uuid>::None),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => sqlite_add(sq, Option::<String>::None),
        }
    }

    fn decode_db(row: &DbRow, col: &str) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;
        match row {
            #[cfg(feature = "postgres")]
            DbRow::Pg(pg) => pg.try_get(col),
            #[cfg(feature = "sqlite")]
            DbRow::Sqlite(sq) => match sq.try_get::<String, _>(col) {
                Ok(text) => {
                    Uuid::parse_str(&text).map_err(|err| sqlx::Error::Decode(Box::new(err)))
                }
                Err(_) => sq.try_get::<Uuid, _>(col),
            },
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
                let col: Vec<Option<&'a Uuid>> = values.collect();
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
                let list: Vec<&'a Uuid> = values.collect();
                pg_add(pg, list)
            }
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => {
                for value in values {
                    sqlite_add(sq, value.hyphenated().to_string())?;
                }
                Ok(())
            }
        }
    }
}

impl ArrayElement for Uuid {}

impl DbCodec for Decimal {
    fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => pg_add(pg, *self),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => sqlite_add(sq, self.to_string()),
        }
    }

    fn bind_null(args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => pg_add(pg, Option::<Decimal>::None),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => sqlite_add(sq, Option::<String>::None),
        }
    }

    fn decode_db(row: &DbRow, col: &str) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;
        match row {
            #[cfg(feature = "postgres")]
            DbRow::Pg(pg) => pg.try_get(col),
            #[cfg(feature = "sqlite")]
            DbRow::Sqlite(sq) => {
                use sqlx::TypeInfo as _;
                use sqlx::ValueRef as _;
                let raw = sq.try_get_raw(col)?;
                match raw.type_info().name() {
                    "INTEGER" => {
                        let v: i64 = sq.try_get(col)?;
                        Ok(Decimal::from(v))
                    }
                    "REAL" => {
                        let v: f64 = sq.try_get(col)?;
                        Decimal::try_from(v)
                            .or_else(|_| Decimal::from_str(&format!("{v}")))
                            .map_err(|err| sqlx::Error::Decode(Box::new(err)))
                    }
                    _ => {
                        if let Ok(text) = sq.try_get::<String, _>(col) {
                            Decimal::from_str(text.trim())
                                .map_err(|err| sqlx::Error::Decode(Box::new(err)))
                        } else if let Ok(v) = sq.try_get::<i64, _>(col) {
                            Ok(Decimal::from(v))
                        } else {
                            let v: f64 = sq.try_get(col)?;
                            Decimal::try_from(v)
                                .or_else(|_| Decimal::from_str(&format!("{v}")))
                                .map_err(|err| sqlx::Error::Decode(Box::new(err)))
                        }
                    }
                }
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
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => {
                let col: Vec<Option<&'a Decimal>> = values.collect();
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
                let list: Vec<&'a Decimal> = values.collect();
                pg_add(pg, list)
            }
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => {
                for value in values {
                    sqlite_add(sq, value.to_string())?;
                }
                Ok(())
            }
        }
    }
}

impl ArrayElement for Decimal {}

impl DbCodec for DateTime<Utc> {
    fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => pg_add(pg, *self),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => {
                sqlite_add(sq, self.format(SQLITE_TIMESTAMP_FORMAT).to_string())
            }
        }
    }

    fn bind_null(args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => pg_add(pg, Option::<DateTime<Utc>>::None),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => sqlite_add(sq, Option::<String>::None),
        }
    }

    fn decode_db(row: &DbRow, col: &str) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;
        match row {
            #[cfg(feature = "postgres")]
            DbRow::Pg(pg) => pg.try_get(col),
            #[cfg(feature = "sqlite")]
            DbRow::Sqlite(sq) => match sq.try_get::<String, _>(col) {
                Ok(text) => DateTime::parse_from_rfc3339(&text)
                    .map(|dt| dt.with_timezone(&Utc))
                    .or_else(|_| {
                        chrono::NaiveDateTime::parse_from_str(&text, "%Y-%m-%d %H:%M:%S%.f")
                            .map(|ndt| ndt.and_utc())
                    })
                    .or_else(|_| sq.try_get::<DateTime<Utc>, _>(col)),
                Err(_) => sq.try_get::<DateTime<Utc>, _>(col),
            },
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
                let col: Vec<Option<&'a DateTime<Utc>>> = values.collect();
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
                let list: Vec<&'a DateTime<Utc>> = values.collect();
                pg_add(pg, list)
            }
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => {
                for value in values {
                    sqlite_add(sq, value.format(SQLITE_TIMESTAMP_FORMAT).to_string())?;
                }
                Ok(())
            }
        }
    }
}

impl ArrayElement for DateTime<Utc> {}

impl DbCodec for NaiveDate {
    fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => pg_add(pg, *self),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => sqlite_add(sq, self.format("%Y-%m-%d").to_string()),
        }
    }

    fn bind_null(args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => pg_add(pg, Option::<NaiveDate>::None),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => sqlite_add(sq, Option::<String>::None),
        }
    }

    fn decode_db(row: &DbRow, col: &str) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;
        match row {
            #[cfg(feature = "postgres")]
            DbRow::Pg(pg) => pg.try_get(col),
            #[cfg(feature = "sqlite")]
            DbRow::Sqlite(sq) => match sq.try_get::<String, _>(col) {
                Ok(text) => NaiveDate::parse_from_str(&text, "%Y-%m-%d")
                    .map_err(|err| sqlx::Error::Decode(Box::new(err))),
                Err(_) => sq.try_get::<NaiveDate, _>(col),
            },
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
                let col: Vec<Option<&'a NaiveDate>> = values.collect();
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
                let list: Vec<&'a NaiveDate> = values.collect();
                pg_add(pg, list)
            }
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => {
                for value in values {
                    sqlite_add(sq, value.format("%Y-%m-%d").to_string())?;
                }
                Ok(())
            }
        }
    }
}

impl ArrayElement for NaiveDate {}

impl DbCodec for serde_json::Value {
    fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            #[cfg(feature = "postgres")]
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
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => pg_add(pg, Option::<serde_json::Value>::None),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => sqlite_add(sq, Option::<String>::None),
        }
    }

    fn decode_db(row: &DbRow, col: &str) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;
        match row {
            #[cfg(feature = "postgres")]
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
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => {
                let col: Vec<Option<&'a serde_json::Value>> = values.collect();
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
                let list: Vec<&'a serde_json::Value> = values.collect();
                pg_add(pg, list)
            }
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => {
                for value in values {
                    let text = serde_json::to_string(value)
                        .map_err(|err| sqlx::Error::Encode(Box::new(err)))?;
                    sqlite_add(sq, text)?;
                }
                Ok(())
            }
        }
    }
}

impl ArrayElement for serde_json::Value {}

impl DbCodec for Vec<u8> {
    fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => pg_add(pg, self.clone()),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => sqlite_add(sq, self.clone()),
        }
    }

    fn bind_null(args: &mut DbArguments) -> Result<(), sqlx::Error> {
        match args {
            #[cfg(feature = "postgres")]
            DbArguments::Pg(pg) => pg_add(pg, Option::<Vec<u8>>::None),
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => sqlite_add(sq, Option::<String>::None),
        }
    }

    fn decode_db(row: &DbRow, col: &str) -> Result<Self, sqlx::Error> {
        use sqlx::Row as _;
        match row {
            #[cfg(feature = "postgres")]
            DbRow::Pg(pg) => pg.try_get(col),
            #[cfg(feature = "sqlite")]
            DbRow::Sqlite(sq) => sq.try_get(col),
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
                let col: Vec<Option<&'a Vec<u8>>> = values.collect();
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
                let list: Vec<&'a Vec<u8>> = values.collect();
                pg_add(pg, list)
            }
            #[cfg(feature = "sqlite")]
            DbArguments::Sqlite(sq) => {
                for value in values {
                    sqlite_add(sq, value.clone())?;
                }
                Ok(())
            }
        }
    }
}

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

/// Encodes a slice of serializable elements as a PostgreSQL array literal string.
#[cfg(feature = "postgres")]
pub(crate) fn to_pg_array_literal<E: Serialize>(elems: &[E]) -> String {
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

#[cfg(feature = "postgres")]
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
