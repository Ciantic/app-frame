use crate::db::models::MODELS;
use appframe::db::ddl::DdlSchema;
use appframe::db::ddl::SchemaSource;

pub static SCHEMA: DdlSchema = DdlSchema {
    name: "email",
    models: &MODELS,
    dependencies: &[],
    source: SchemaSource::Generated,
};
