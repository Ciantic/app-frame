use crate::db::models::MODELS;
use dbkit::schema::Schema;
use dbkit::schema::SchemaSource;

pub static SCHEMA: Schema = Schema {
    name: "invoice",
    path: concat!(env!("CARGO_MANIFEST_DIR"), "/src/db/schema.sql"),
    sql: include_str!("schema.sql"),
    models: &MODELS,
    dependencies: &[&user_service::db::schema::SCHEMA],
    source: SchemaSource::Generated,
};
