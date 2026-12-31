use appframe::db::DbType;
use appframe::payload;

/// An email address as stored.
#[payload]
#[derive(Hash, sqlx::Type, appframe::validation::Validate, DbType)]
#[db(pgtype = "text")]
#[db(sqlite_type = "text")]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct EmailAddress(#[validate(email)] pub String);
