use appframe::db::DbType;
use appframe::payload;
use rust_decimal::Decimal;

/// A tax rate as a fraction, stored as `numeric(5,4)`; `0.255` is 25.5%.
#[payload]
#[derive(Copy, PartialOrd, Ord, sqlx::Type, DbType)]
#[db(pgtype = "numeric(5,4)")]
#[db(sqlite_type = "decimal_text")]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct TaxRate(pub Decimal);
