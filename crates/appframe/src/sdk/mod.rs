//! TypeScript and Zod v4 SDK generation from `api::Router` and `ApiSpec`.

pub mod query;
pub mod spec;
pub mod ts;
pub mod zod;

pub use query::QueryTsExtension;
pub use spec::ApiSpec;
pub use spec::ApiSpecError;
pub use spec::RouteSpec;
pub use spec::StreamRouteSpec;
pub use ts::TsExtension;
pub use ts::TsFiles;
pub use ts::TsOptions;
pub use ts::TsRouteEmit;
pub use ts::TsSchemasEmit;
pub use ts::TsTypesEmit;
pub use ts::emit_ts;
pub use ts::emit_ts_types_module;
pub use ts::permission_descriptor_fields;
pub use ts::render_ts_type;
pub use ts::write_ts;
pub use zod::EmitOptions;
pub use zod::TimestampTarget;
