use appframe::db::DbType;
use appframe::payload;

/// A unit of measure such as `h` or `pcs`.
#[payload]
#[derive(Hash, sqlx::Type, appframe::validation::Validate, DbType)]
#[db(pgtype = "text")]
#[db(sqlite_type = "text")]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct Unit(#[validate(length(min = 1))] pub String);
