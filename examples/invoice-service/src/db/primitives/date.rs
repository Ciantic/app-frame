use appframe::db::DbType;
use appframe::payload;
use chrono::NaiveDate;

/// A calendar date without a time or zone, stored as `date`.
#[payload]
#[derive(Copy, PartialOrd, Ord, Hash, sqlx::Type, DbType)]
#[db(pgtype = "date")]
#[db(sqlite_type = "text")]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct Date(pub NaiveDate);
