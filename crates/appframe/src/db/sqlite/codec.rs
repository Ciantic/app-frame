use super::SQLITE_TIMESTAMP_FORMAT;
use chrono::DateTime;
use chrono::NaiveDate;
use chrono::Utc;
use rust_decimal::Decimal;
use serde::Serialize;
use serde::de::DeserializeOwned;
use sqlx::Row;
use sqlx::sqlite::SqliteArguments;
use sqlx::sqlite::SqliteRow;
use uuid::Uuid;

pub(crate) fn sqlite_add<T>(args: &mut SqliteArguments, value: T) -> Result<(), sqlx::Error>
where
    T: sqlx::Type<sqlx::Sqlite> + sqlx::Encode<'static, sqlx::Sqlite>,
{
    use sqlx::Arguments as _;
    args.add(value).map_err(sqlx::Error::Encode)
}

pub(crate) trait SqliteValue: Sized {
    fn bind_sqlite(&self, args: &mut SqliteArguments) -> sqlx::Result<()>;

    fn bind_sqlite_null(args: &mut SqliteArguments) -> sqlx::Result<()> {
        sqlite_add(args, Option::<String>::None)
    }

    fn decode_sqlite(row: &SqliteRow, col: &str) -> sqlx::Result<Self>;

    fn bind_sqlite_list_refs<'a>(
        values: impl Iterator<Item = &'a Self>,
        args: &mut SqliteArguments,
    ) -> sqlx::Result<()>
    where
        Self: 'a,
    {
        for value in values {
            value.bind_sqlite(args)?;
        }
        Ok(())
    }
}

macro_rules! native {
    ($($ty:ty),*) => {$(
        impl SqliteValue for $ty {
            fn bind_sqlite(&self, args: &mut SqliteArguments) -> sqlx::Result<()> {
                sqlite_add(args, self.clone())
            }

            fn decode_sqlite(row: &SqliteRow, col: &str) -> sqlx::Result<Self> {
                row.try_get(col)
            }
        }
    )*};
}

native!(String, bool, i16, i32, i64, f32, f64, Vec<u8>);

impl SqliteValue for Uuid {
    fn bind_sqlite(&self, sq: &mut SqliteArguments) -> sqlx::Result<()> {
        sqlite_add(sq, self.hyphenated().to_string())
    }

    fn decode_sqlite(sq: &SqliteRow, col: &str) -> sqlx::Result<Self> {
        match sq.try_get::<String, _>(col) {
            Ok(text) => Uuid::parse_str(&text).map_err(|err| sqlx::Error::Decode(Box::new(err))),
            Err(_) => sq.try_get::<Uuid, _>(col),
        }
    }
}

impl SqliteValue for Decimal {
    fn bind_sqlite(&self, sq: &mut SqliteArguments) -> sqlx::Result<()> {
        sqlite_add(sq, self.to_string())
    }

    fn decode_sqlite(sq: &SqliteRow, col: &str) -> sqlx::Result<Self> {
        use sqlx::TypeInfo;
        use sqlx::ValueRef;
        match sq.try_get_raw(col)?.type_info().name() {
            "INTEGER" => Ok(Decimal::from(sq.try_get::<i64, _>(col)?)),
            "REAL" => Decimal::try_from(sq.try_get::<f64, _>(col)?)
                .map_err(|err| sqlx::Error::Decode(Box::new(err))),
            _ => Decimal::from_str_exact(sq.try_get::<String, _>(col)?.trim())
                .map_err(|err| sqlx::Error::Decode(Box::new(err))),
        }
    }
}

impl SqliteValue for DateTime<Utc> {
    fn bind_sqlite(&self, sq: &mut SqliteArguments) -> sqlx::Result<()> {
        sqlite_add(sq, self.format(SQLITE_TIMESTAMP_FORMAT).to_string())
    }

    fn decode_sqlite(sq: &SqliteRow, col: &str) -> sqlx::Result<Self> {
        match sq.try_get::<String, _>(col) {
            Ok(text) => DateTime::parse_from_rfc3339(&text)
                .map(|dt| dt.with_timezone(&Utc))
                .or_else(|_| {
                    chrono::NaiveDateTime::parse_from_str(&text, "%Y-%m-%d %H:%M:%S%.f")
                        .map(|ndt| ndt.and_utc())
                })
                .or_else(|_| sq.try_get::<DateTime<Utc>, _>(col)),
            Err(_) => sq.try_get::<DateTime<Utc>, _>(col),
        }
    }
}

impl SqliteValue for NaiveDate {
    fn bind_sqlite(&self, sq: &mut SqliteArguments) -> sqlx::Result<()> {
        sqlite_add(sq, self.format("%Y-%m-%d").to_string())
    }

    fn decode_sqlite(sq: &SqliteRow, col: &str) -> sqlx::Result<Self> {
        match sq.try_get::<String, _>(col) {
            Ok(text) => NaiveDate::parse_from_str(&text, "%Y-%m-%d")
                .map_err(|err| sqlx::Error::Decode(Box::new(err))),
            Err(_) => sq.try_get::<NaiveDate, _>(col),
        }
    }
}

impl SqliteValue for serde_json::Value {
    fn bind_sqlite(&self, sq: &mut SqliteArguments) -> sqlx::Result<()> {
        let text = serde_json::to_string(self).map_err(|err| sqlx::Error::Encode(Box::new(err)))?;
        sqlite_add(sq, text)
    }

    fn decode_sqlite(sq: &SqliteRow, col: &str) -> sqlx::Result<Self> {
        let text: String = sq.try_get(col)?;
        serde_json::from_str(&text).map_err(|err| sqlx::Error::Decode(Box::new(err)))
    }
}

impl<E: crate::db::ArrayElement> SqliteValue for Vec<E> {
    fn bind_sqlite(&self, args: &mut SqliteArguments) -> sqlx::Result<()> {
        let text = serde_json::to_string(self).map_err(|err| sqlx::Error::Encode(Box::new(err)))?;
        sqlite_add(args, text)
    }

    fn decode_sqlite(row: &SqliteRow, col: &str) -> sqlx::Result<Self> {
        let text: String = row.try_get(col)?;
        serde_json::from_str(&text).map_err(|err| sqlx::Error::Decode(Box::new(err)))
    }

    fn bind_sqlite_list_refs<'a>(
        _values: impl Iterator<Item = &'a Self>,
        _args: &mut SqliteArguments,
    ) -> sqlx::Result<()>
    where
        Self: 'a,
    {
        Err(sqlx::Error::Protocol(
            "nested array list binding is not supported".into(),
        ))
    }
}

pub(crate) fn bind_json_sqlite<T: Serialize>(
    value: &T,
    args: &mut SqliteArguments,
) -> sqlx::Result<()> {
    let text = serde_json::to_string(value).map_err(|err| sqlx::Error::Encode(Box::new(err)))?;
    sqlite_add(args, text)
}

pub(crate) fn bind_json_null_sqlite(args: &mut SqliteArguments) -> sqlx::Result<()> {
    sqlite_add(args, Option::<String>::None)
}

pub(crate) fn decode_json_sqlite<T: DeserializeOwned>(
    row: &SqliteRow,
    col: &str,
) -> sqlx::Result<T> {
    let text: String = row.try_get(col)?;
    serde_json::from_str(&text).map_err(|err| sqlx::Error::ColumnDecode {
        index: col.to_owned(),
        source: Box::new(err),
    })
}

pub(crate) fn bind_json_list_refs_sqlite<'a, T: Serialize + 'a>(
    values: impl Iterator<Item = &'a T>,
    args: &mut SqliteArguments,
) -> sqlx::Result<()> {
    for value in values {
        bind_json_sqlite(value, args)?;
    }
    Ok(())
}
