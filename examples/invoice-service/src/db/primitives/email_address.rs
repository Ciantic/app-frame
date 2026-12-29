use appframe::db::DbType;
use serde::Deserialize;
use serde::Serialize;

/// An email address as stored.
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
pub struct EmailAddress(#[validate(email)] pub String);
