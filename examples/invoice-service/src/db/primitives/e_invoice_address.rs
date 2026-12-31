use appframe::db::DbType;
use appframe::payload;

/// A Finnish e-invoice address (verkkolaskuosoite).
#[payload]
#[derive(Hash, sqlx::Type, appframe::validation::Validate, DbType)]
#[db(pgtype = "text")]
#[db(sqlite_type = "text")]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct EInvoiceAddress(#[validate(length(min = 1))] pub String);
