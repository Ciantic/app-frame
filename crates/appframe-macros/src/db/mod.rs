pub mod annotations;
pub mod codec;
pub mod columns;
pub mod db_type;
pub mod delete;
pub mod dsl;
pub mod insert;
pub mod keys;
pub mod merge;
pub mod model;
pub mod patch;
pub mod projection;
pub mod query;
pub mod value;

use syn::Expr;

pub(crate) fn optional<T: ToString>(name: Option<T>) -> Expr {
    match name {
        Some(name) => {
            let name = name.to_string();
            syn::parse_quote!(::core::option::Option::Some(#name))
        }
        None => syn::parse_quote!(::core::option::Option::None),
    }
}

fn storage_tokens(
    ty: &syn::Type,
    types: &annotations::ColumnType,
    defaults: &annotations::ColumnDefault,
) -> [proc_macro2::TokenStream; 4] {
    use quote::quote;
    let (pg_type, sqlite_type) = match types {
        annotations::ColumnType::Declared(pg, sq) => (quote!(#pg), quote!(#sq)),
        annotations::ColumnType::Inherited => (
            quote!(<#ty as ::appframe::db::DbType>::PG_TYPE),
            quote!(<#ty as ::appframe::db::DbType>::SQLITE_TYPE),
        ),
    };
    let (pg_default, sqlite_default) = match defaults {
        annotations::ColumnDefault::Declared(pg, sq) => (
            quote!(::core::option::Option::Some(#pg)),
            quote!(::core::option::Option::Some(#sq)),
        ),
        annotations::ColumnDefault::Inherited => (
            quote!(<#ty as ::appframe::db::DbType>::PG_DEFAULT),
            quote!(<#ty as ::appframe::db::DbType>::SQLITE_DEFAULT),
        ),
        annotations::ColumnDefault::None => (
            quote!(::core::option::Option::None),
            quote!(::core::option::Option::None),
        ),
    };
    [pg_type, sqlite_type, pg_default, sqlite_default]
}
