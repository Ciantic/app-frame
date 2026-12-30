//! Type-safe JSON column wrapper `Json<T>` and shared JSON codec helpers for `#[derive(DbJson)]`.

use crate::db::ArrayElement;
use crate::db::DbArguments;
use crate::db::DbCodec;
use crate::db::DbRow;
use crate::db::DbType;
use crate::db::DialectSql;
use crate::db::ScalarKind;
use crate::db::ValueKind;
use crate::schema::Schema;
use crate::schema::SchemaExpr;
use crate::validation::Validate;
use crate::validation::ValidationContext;
use serde::Deserialize;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::ops::Deref;
use std::ops::DerefMut;

/// Transparent wrapper storing any `Serialize`/`DeserializeOwned` type in a JSON column (`jsonb` / `text`).
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Json<T>(pub T);

impl<T> Json<T> {
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for Json<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

impl<T> Deref for Json<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> DerefMut for Json<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl<T> AsRef<T> for Json<T> {
    fn as_ref(&self) -> &T {
        &self.0
    }
}

impl<T> AsMut<T> for Json<T> {
    fn as_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T> DbType for Json<T> {
    const SQL_TYPE: DialectSql = DialectSql {
        postgres: "jsonb",
        sqlite: "text",
    };
}

impl<T: Serialize + DeserializeOwned> DbCodec for Json<T> {
    const VALUE_KIND: ValueKind = ValueKind::Scalar(ScalarKind::Json);

    fn bind_db(&self, args: &mut DbArguments) -> Result<(), sqlx::Error> {
        bind_json(&self.0, args)
    }

    fn bind_null(args: &mut DbArguments) -> Result<(), sqlx::Error> {
        bind_json_null(args)
    }

    fn decode_db(row: &DbRow, col: &str) -> Result<Self, sqlx::Error> {
        decode_json(row, col).map(Self)
    }

    fn bind_list_refs<'a>(
        values: impl Iterator<Item = &'a Self>,
        args: &mut DbArguments,
    ) -> Result<(), sqlx::Error>
    where
        Self: 'a,
    {
        bind_json_list_refs(values.map(|v| &v.0), args)
    }
}

#[cfg(feature = "postgres")]
impl<T: Serialize> crate::db::postgres::PgColumn for Json<T> {
    fn bind_column<'a>(
        values: impl Iterator<Item = Option<&'a Self>>,
        args: &mut sqlx::postgres::PgArguments,
    ) -> sqlx::Result<()>
    where
        Self: 'a,
    {
        crate::db::postgres::bind_json_column(values.map(|opt| opt.map(|v| &v.0)), args)
    }
}

#[cfg(feature = "postgres")]
impl<T: Serialize + DeserializeOwned> crate::db::postgres::PgArrayElement for Json<T> {
    fn bind_pg_vec(values: &[Self], args: &mut sqlx::postgres::PgArguments) -> sqlx::Result<()> {
        crate::db::postgres::bind_json_vec(values, args)
    }

    fn bind_pg_vec_null(args: &mut sqlx::postgres::PgArguments) -> sqlx::Result<()> {
        crate::db::postgres::bind_json_vec_null(args)
    }

    fn decode_pg_vec(row: &sqlx::postgres::PgRow, col: &str) -> sqlx::Result<Vec<Self>> {
        crate::db::postgres::decode_json_vec(row, col)
    }
}

impl<T: Serialize + DeserializeOwned> ArrayElement for Json<T> {}

impl<T: Schema> Schema for Json<T> {
    fn schema() -> SchemaExpr {
        T::schema()
    }
}

impl<T: Validate> Validate for Json<T> {
    fn validate_into(&self, ctx: &mut ValidationContext) {
        self.0.validate_into(ctx);
    }
}

#[doc(hidden)]
pub fn bind_json<T: Serialize>(value: &T, args: &mut DbArguments) -> Result<(), sqlx::Error> {
    match args {
        #[cfg(feature = "postgres")]
        DbArguments::Pg(pg) => crate::db::postgres::bind_json_pg(value, pg),
        #[cfg(feature = "sqlite")]
        DbArguments::Sqlite(sq) => crate::db::sqlite::codec::bind_json_sqlite(value, sq),
    }
}

#[doc(hidden)]
pub fn bind_json_null(args: &mut DbArguments) -> Result<(), sqlx::Error> {
    match args {
        #[cfg(feature = "postgres")]
        DbArguments::Pg(pg) => crate::db::postgres::bind_json_null_pg(pg),
        #[cfg(feature = "sqlite")]
        DbArguments::Sqlite(sq) => crate::db::sqlite::codec::bind_json_null_sqlite(sq),
    }
}

#[doc(hidden)]
pub fn decode_json<T: DeserializeOwned>(row: &DbRow, col: &str) -> Result<T, sqlx::Error> {
    match row {
        #[cfg(feature = "postgres")]
        DbRow::Pg(pg) => crate::db::postgres::decode_json_pg(pg, col),
        #[cfg(feature = "sqlite")]
        DbRow::Sqlite(sq) => crate::db::sqlite::codec::decode_json_sqlite(sq, col),
    }
}

#[doc(hidden)]
pub fn bind_json_list_refs<'a, T: Serialize + 'a>(
    values: impl Iterator<Item = &'a T>,
    args: &mut DbArguments,
) -> Result<(), sqlx::Error> {
    match args {
        #[cfg(feature = "postgres")]
        DbArguments::Pg(pg) => crate::db::postgres::bind_json_list_refs_pg(values, pg),
        #[cfg(feature = "sqlite")]
        DbArguments::Sqlite(sq) => crate::db::sqlite::codec::bind_json_list_refs_sqlite(values, sq),
    }
}
