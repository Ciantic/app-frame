use crate::db::models::MODELS;
use dbkit::schema::Schema;
use dbkit::schema::SchemaSource;

pub static SCHEMA: Schema = Schema {
    name: "email",
    models: &MODELS,
    dependencies: &[],
    source: SchemaSource::Generated,
};
