use appframe::payload;

/// An email address as stored; sanitization and validation are separate steps.
#[payload]
#[derive(Hash, sqlx::Type, appframe::validation::Validate, appframe::db::DbCodec)]
#[schema(inline)]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct Email(#[validate(email)] pub String);
