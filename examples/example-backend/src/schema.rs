use dbkit::TableMeta;
use dbkit::schema::Schema;
use dbkit::schema::SchemaSource;
use std::sync::LazyLock;

static MODELS: LazyLock<Vec<TableMeta>> = LazyLock::new(Vec::new);

pub static SCHEMA: Schema = Schema {
    name: "example-backend",
    sql: "",
    models: &MODELS,
    dependencies: &[&invoice_service::db::schema::SCHEMA],
    source: SchemaSource::Generated,
};
