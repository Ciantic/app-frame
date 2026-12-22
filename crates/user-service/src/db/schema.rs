use crate::db::models::MODELS;
pub use crate::db::models::UserSchema;
use appframe::db::ddl::DdlSchema;
use appframe::db::ddl::SchemaSource;

pub static SCHEMA: DdlSchema = DdlSchema {
    name: "user",
    models: &MODELS,
    dependencies: &[],
    source: SchemaSource::Generated,
};
