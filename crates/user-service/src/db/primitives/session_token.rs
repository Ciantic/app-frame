use serde::Deserialize;
use serde::Serialize;

/// A session or magic-link token, stored only as its hash.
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
pub struct SessionToken(#[validate(length(min = 1))] pub String);

#[cfg(test)]
mod tests {
    use super::*;
    use appframe::validation::Validate;

    #[test]
    fn rejects_empty() {
        assert!(SessionToken(String::new()).validate().is_err());
    }

    #[test]
    fn accepts_non_empty() {
        assert!(SessionToken("hash".to_owned()).validate().is_ok());
    }
}
