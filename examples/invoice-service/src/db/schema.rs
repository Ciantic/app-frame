use crate::db::models::MODELS;
use dbkit::schema::Schema;
use dbkit::schema::SchemaSource;

pub static SCHEMA: Schema = Schema {
    name: "invoice",
    models: &MODELS,
    dependencies: &[&user_service::db::schema::SCHEMA],
    source: SchemaSource::Generated,
};
