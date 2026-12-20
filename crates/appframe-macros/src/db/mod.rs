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
) -> [proc_macro2::TokenStream; 2] {
    use quote::quote;
    let sql_type = match types {
        annotations::ColumnType::Declared(pg, sq) => {
            quote!(::appframe::db::DialectSql { postgres: #pg, sqlite: #sq })
        }
        annotations::ColumnType::Inherited => quote!(<#ty as ::appframe::db::DbType>::SQL_TYPE),
    };
    let default_sql = match defaults {
        annotations::ColumnDefault::Declared(pg, sq) => quote!(
            ::core::option::Option::Some(::appframe::db::DialectSql { postgres: #pg, sqlite: #sq })
        ),
        annotations::ColumnDefault::Inherited => {
            quote!(<#ty as ::appframe::db::DbType>::DEFAULT_SQL)
        }
        annotations::ColumnDefault::None => quote!(::core::option::Option::None),
    };
    [sql_type, default_sql]
}
