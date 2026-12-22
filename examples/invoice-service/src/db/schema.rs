pub use crate::db::models::InvoiceSchema;
use crate::db::models::MODELS;
use appframe::db::ddl::DdlSchema;
use appframe::db::ddl::SchemaSource;

pub static SCHEMA: DdlSchema = DdlSchema {
    name: "invoice",
    models: &MODELS,
    dependencies: &[&user_service::db::schema::SCHEMA],
    source: SchemaSource::Generated,
};

pub type InvoiceDb<B = appframe::db::AnyDialect> = appframe::db::DbFor<InvoiceSchema, B>;
