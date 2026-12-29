use appframe::db::DbType;
use serde::Deserialize;
use serde::Serialize;

/// A language tag the invoice can be rendered in, such as `en` or `fi`.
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
pub struct Language(#[validate(length(min = 1))] pub String);
