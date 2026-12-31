use appframe::db::DbType;
use appframe::payload;

/// An operator that routes a customer's e-invoices.
#[payload]
#[derive(Hash, sqlx::Type, appframe::validation::Validate, DbType)]
#[db(pgtype = "text")]
#[db(sqlite_type = "text")]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct EInvoiceOperator(#[validate(length(min = 1))] pub String);
