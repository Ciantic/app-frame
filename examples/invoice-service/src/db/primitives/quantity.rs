use appframe::db::DbType;
use appframe::payload;
use rust_decimal::Decimal;

/// A number of billed units, stored as `numeric(12,3)`.
#[payload]
#[derive(Copy, PartialOrd, Ord, sqlx::Type, DbType)]
#[db(pgtype = "numeric(12,3)")]
#[db(sqlite_type = "decimal_text")]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct Quantity(pub Decimal);
