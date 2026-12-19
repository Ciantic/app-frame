use appframe::db::TableMeta;
use appframe::db::ddl::DdlSchema;
use appframe::db::ddl::SchemaSource;
use std::sync::LazyLock;

static MODELS: LazyLock<Vec<TableMeta>> = LazyLock::new(Vec::new);

pub static SCHEMA: DdlSchema = DdlSchema {
    name: "http-custom-permissions",
    models: &MODELS,
    dependencies: &[],
    source: SchemaSource::Handwritten(appframe::db::DialectSql {
        postgres: include_str!("postgres.sql"),
        sqlite: include_str!("sqlite.sql"),
    }),
};
