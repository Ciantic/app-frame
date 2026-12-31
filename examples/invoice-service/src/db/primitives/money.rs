use appframe::db::DbType;
use appframe::payload;
use rust_decimal::Decimal;

/// An amount of money in the invoice currency, stored as `numeric(14,2)`.
#[payload]
#[derive(Copy, PartialOrd, Ord, sqlx::Type, DbType)]
#[db(pgtype = "numeric(14,2)")]
#[db(sqlite_type = "decimal_text")]
#[db(pgdefault = "0")]
#[db(sqlite_default = "0")]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct Money(pub Decimal);
