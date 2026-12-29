use appframe::db::DbType;
use serde::Deserialize;
use serde::Serialize;

/// A unit of measure such as `h` or `pcs`.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    sqlx::Type,
    appframe::validation::Validate,
    DbType,
)]
#[db(pgtype = "text")]
#[db(sqlite_type = "text")]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct Unit(#[validate(length(min = 1))] pub String);
