//! Target-neutral wire and domain schema AST, `Schema` trait, registry, and query metadata specs.

pub mod core;
pub mod expr;
pub mod query_spec;
pub mod registry;

pub use appframe_macros::Schema;
pub use core::FallbackSchema;
pub use core::HasSchema;
pub use core::Schema;
pub use core::SchemaProbe;
pub use expr::SchemaExpr;
pub use expr::SchemaField;
pub use query_spec::FilterOperator;
pub use query_spec::QueryEntitySpec;
pub use query_spec::QueryFieldSpec;
pub use query_spec::QueryRelationCardinality;
pub use query_spec::QueryRelationSpec;
pub use query_spec::QueryRouteSpec;
pub use registry::NamedSchemaDef;
pub use registry::SchemaRegistry;
pub use registry::SchemaRegistryError;
