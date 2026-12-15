use appframe::db::TableMeta;
use appframe::db::ddl::DdlSchema;
use appframe::db::ddl::SchemaSource;
use std::sync::LazyLock;

static MODELS: LazyLock<Vec<TableMeta>> = LazyLock::new(Vec::new);

pub static SCHEMA: DdlSchema = DdlSchema {
    name: "http-custom-permissions",
    models: &MODELS,
    dependencies: &[],
    source: SchemaSource::Handwritten(include_str!("schema.sql")),
};
