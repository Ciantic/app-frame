//! Proc macros for `appframe`: DB models/queries/mutations, `Stateful`, and `#[http_route(...)]`.

mod db;
mod http;
mod payload;
mod schema;
mod state;
mod validation;

use proc_macro::TokenStream;
use syn::DeriveInput;
use syn::ItemFn;
use syn::parse_macro_input;

/// Derives Debug, Clone, PartialEq, Eq, Serialize, Deserialize, and Schema. Omits named fields set to `None`.
#[proc_macro_attribute]
pub fn payload(args: TokenStream, input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);
    payload::expand(args.into(), input)
        .unwrap_or_else(syn::Error::into_compile_error)
        .into()
}

/// Generates a model and its database implementations from the schema DSL.
#[proc_macro]
pub fn db_model(input: TokenStream) -> TokenStream {
    match db::dsl::expand(input.into()) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Reads a model's `#[db(...)]` annotations and generates `impl appframe::db::Model`.
#[proc_macro_derive(DbModel, attributes(db, db_backend))]
pub fn derive_db_model(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match appframe_codegen::derive(&input, appframe_codegen::Operation::Model) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `impl appframe::db::DbCodec` for a one-field tuple newtype.
#[proc_macro_derive(DbCodec)]
pub fn derive_db_codec(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match db::codec::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Records PostgreSQL and SQLite types and optional defaults in `impl appframe::db::DbType`.
#[proc_macro_derive(DbType, attributes(db))]
pub fn derive_db_type(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match db::db_type::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `DbType`, `DbCodec`, `PgColumn`, and `ArrayElement` for a JSON-serialized struct or enum.
#[proc_macro_derive(DbJson, attributes(db))]
pub fn derive_db_json(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match db::json::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `<Model>Patch` and `Model::patch`.
#[proc_macro_derive(DbPatch, attributes(db))]
pub fn derive_db_patch(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match appframe_codegen::derive(&input, appframe_codegen::Operation::Patch) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `<Model>Merge` and `Model::merge` for atomic full-record upserts.
#[proc_macro_derive(DbMerge, attributes(db))]
pub fn derive_db_merge(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match appframe_codegen::derive(&input, appframe_codegen::Operation::Merge) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `<Model>Insert` and `Model::insert`.
#[proc_macro_derive(DbInsert, attributes(db))]
pub fn derive_db_insert(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match appframe_codegen::derive(&input, appframe_codegen::Operation::Insert) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Adds `Model::delete(entries)`.
#[proc_macro_derive(DbDelete, attributes(db))]
pub fn derive_db_delete(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match appframe_codegen::derive(&input, appframe_codegen::Operation::Delete) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `impl From<&T> for T` for a one-field tuple struct, so a column handle takes `&value`.
#[proc_macro_derive(DbValue)]
pub fn derive_db_value(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match db::value::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `<Model>Column`, `<Model>Columns`, `<Model>Select`, `Model::query()`, and `impl appframe::db::Queryable`.
#[proc_macro_derive(DbQuery, attributes(db))]
pub fn derive_db_query(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match appframe_codegen::derive(&input, appframe_codegen::Operation::Query) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Generates `appframe::db::QueryProjection<Model>` for a static DTO projection struct.
#[proc_macro_derive(DbProjection, attributes(db))]
pub fn derive_db_projection(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match db::projection::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[proc_macro_derive(Stateful, attributes(state))]
pub fn derive_stateful(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match state::stateful::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Derives `appframe::schema::Schema` from struct/enum definitions and `#[serde]`/`#[validate]`/`#[schema]` attrs.
#[proc_macro_derive(Schema, attributes(schema))]
pub fn derive_schema(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match schema::expand(&input) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Derives `appframe::validation::Validate` from struct/enum definitions and `#[validate]`/`#[serde]` attrs.
#[proc_macro_derive(Validate, attributes(validate))]
pub fn derive_validate(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match validation::expand(&input, false) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

/// Derives `appframe::validation::ValidateFields` for types supplying a manual `impl Validate`.
#[proc_macro_derive(ValidateFields, attributes(validate))]
pub fn derive_validate_fields(input: TokenStream) -> TokenStream {
    let input = parse_macro_input!(input as DeriveInput);

    match validation::expand(&input, true) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[proc_macro_attribute]
pub fn http_route(args: TokenStream, item: TokenStream) -> TokenStream {
    let func = parse_macro_input!(item as ItemFn);

    match http::route::expand(args.into(), func) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}

#[proc_macro_attribute]
pub fn ws_route(args: TokenStream, item: TokenStream) -> TokenStream {
    let func = parse_macro_input!(item as ItemFn);

    match http::ws_route::expand(args.into(), func) {
        Ok(tokens) => tokens.into(),
        Err(error) => error.to_compile_error().into(),
    }
}
