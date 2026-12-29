use serde::Deserialize;
use serde::Serialize;

/// An email address as stored; sanitization and validation are separate steps.
#[derive(
    Debug,
    Clone,
    PartialEq,
    Eq,
    Hash,
    Serialize,
    Deserialize,
    sqlx::Type,
    appframe::validation::Validate,
    appframe::db::DbCodec,
)]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct Email(#[validate(email)] pub String);
