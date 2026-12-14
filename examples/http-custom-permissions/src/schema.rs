use dbkit::TableMeta;
use dbkit::schema::Schema;
use dbkit::schema::SchemaSource;
use std::sync::LazyLock;

static MODELS: LazyLock<Vec<TableMeta>> = LazyLock::new(Vec::new);

pub static SCHEMA: Schema = Schema {
    name: "http-custom-permissions",
    models: &MODELS,
    dependencies: &[],
    source: SchemaSource::Handwritten(include_str!("schema.sql")),
};
