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
