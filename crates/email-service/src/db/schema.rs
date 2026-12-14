use crate::db::models::MODELS;
use dbkit::schema::Schema;
use dbkit::schema::SchemaSource;

pub static SCHEMA: Schema = Schema {
    name: "email",
    path: concat!(env!("CARGO_MANIFEST_DIR"), "/src/db/schema.sql"),
    sql: include_str!("schema.sql"),
    models: &MODELS,
    dependencies: &[],
    source: SchemaSource::Handwritten,
};
