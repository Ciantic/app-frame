use appframe::db::DbType;
use chrono::NaiveDate;
use serde::Deserialize;
use serde::Serialize;

/// A calendar date without a time or zone, stored as `date`.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    sqlx::Type,
    garde::Validate,
    DbType,
)]
#[db(pgtype = "date")]
#[db(sqlite_type = "text")]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct Date(#[garde(skip)] pub NaiveDate);
