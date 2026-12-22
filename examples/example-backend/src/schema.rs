use appframe::db::DatabaseSpec;
use appframe::db::TableMeta;
use appframe::db::ddl::DdlSchema;
use appframe::db::ddl::SchemaSource;
use std::sync::LazyLock;

static MODELS: LazyLock<Vec<TableMeta>> = LazyLock::new(|| {
    BusinessDb::schema()
        .expect("invalid business schema")
        .tables
});

pub static SCHEMA: DdlSchema = DdlSchema {
    name: "example-backend",
    models: &MODELS,
    dependencies: &[],
    source: SchemaSource::Generated,
};

appframe::database! {
    pub BusinessDb: appframe::db::AnyDialect {
        user_service::db::schema::UserSchema,
        invoice_service::db::schema::InvoiceSchema,
    }
}
