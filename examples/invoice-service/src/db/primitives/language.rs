use appframe::db::DbType;
use appframe::payload;

/// A language tag the invoice can be rendered in, such as `en` or `fi`.
#[payload]
#[derive(Hash, sqlx::Type, appframe::validation::Validate, DbType)]
#[db(pgtype = "text")]
#[db(sqlite_type = "text")]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct Language(#[validate(length(min = 1))] pub String);
